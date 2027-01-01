// An answer and the files it names: which of them are there is asked of the workspace once the answer is on the screen; a name whose file is there can be pressed
// — a small menu —, and what the answer hands over stands under it (Answer.svelte, AnswerFiles.svelte). The names are marked by answerMarks.ts by the rule of
// answerFiles.ts, which file a name means is told by answerWhere.ts, the folders are read by wsFolders.ts, what the turn wrote is told by turnFiles.ts.
import { SvelteMap, SvelteSet } from 'svelte/reactivity';
import { api, OfflineError, told } from './api';
import { WS_DOWN, WS_SILENT } from './i18n/said';
import { doubtful, endOf, givesWay, handed, isResult, kindOf, last, ofWork, shelfOf, shownName, type Name, type Seen } from './answerFiles';
import { nameOf } from './answerMarks';
import { whereTo } from './answerWhere';
import { hurried, sizeWords } from './fileLook';
import { t } from './i18n';
import { namesIn } from './Md.svelte';
import { menu, type MenuItem } from './menu.svelte';
import { actions, data, msg, touch } from './state.svelte';
import { toast } from './toast.svelte';
import { NO_TURN, type Turn } from './turnFiles';
import { foldersIn, homeOf, KEEP, lookAt, readAhead, type Found } from './wsFolders';

/** the workspace gives no file larger than this (agentd fs.rs `MAX_FILE`) */
export const MAX_FILE = 64 * 1024 * 1024;
/** how many names of one answer are looked at (two hundred letters in one folder are one request), and how many requests one look may cost; how long a workspace that did not answer is left in peace (a press asks at once), and how long a look waits
 *  for the slowest folder before it shows what it knows, ms */
const NAMES = 600, ASKS = 20, PEACE = 20_000, SLOW = 2000;

// ---------- the workspace
/** whether its files can be asked of: '' — the tree does not say */
export type Up = 'up' | 'starts' | 'down' | 'silent' | 'offline' | '';
/** the workspaces that did not answer, and until when they are left in peace */
const silent = new SvelteMap<string, number>();
export function upOf(ws: string): Up {
  if (data.wsOffline) return 'offline'; const p = data.project(ws); if (!p) return '';
  if (p.status !== 'running') return p.kind === 'host' ? 'silent' : data.startingOf(ws) ? 'starts' : 'down'; return p.reachable === false ? 'silent' : 'up';
}
/** …and what is said of one that gives nothing: a way to start it with it. (An owner's server is not started from here) */
function sayDown(ws: string, up: Up): void {
  if (up === 'offline') toast(t('api.offline'), 'bad'); else if (up === 'starts') toast(t('ask.wsStarting', { ws }), 'info');
  else toast(t(up === 'down' ? 'af.down' : 'af.silent'), 'info', data.project(ws)?.kind === 'host' ? undefined : { label: t('panel.start'), run: () => void actions.startWorkspace(ws) });
}
/** Why nothing came, in the owner's words: the core's sentences name its own parts ("agentd does not answer: …", "workspace … is not
running") */
function sayWhy(ws: string, e: unknown): void {
  const words = msg(e); if (e instanceof OfflineError) toast(words, 'bad'); else if (WS_DOWN.test(told(e))) sayDown(ws, 'down'); else if (WS_SILENT.test(told(e))) sayDown(ws, 'silent'); else toast(words, 'bad');
}

/** Where a chat stands: its workspace, the folder its relative names are told from ('' — not known yet), whether something lies over it, and the way to "Files" beside it (none — there is no such tab) */
export interface Place { readonly ws: string; readonly dir: string; readonly covered?: boolean; readonly show?: (path: string, dir: boolean) => void }

// ---------- the hand that scrolls
/** While a feed is scrolled nothing is asked and nothing is drawn anew: what is only passed by costs nothing, and the hand does not stumble — one tile more lays the whole of a long feed out again. (A feed that follows its end moves by itself) */
const REST = 160; let moved = -Infinity;
if (typeof document !== 'undefined') document.addEventListener('scroll', (e) => { if ((e.target as HTMLElement).dataset?.following !== 'true') moved = performance.now(); }, { capture: true, passive: true });
/** how long until the hand has been still for a moment, ms */
export const restless = (): number => Math.max(0, moved + REST - performance.now());
async function still(): Promise<void> { for (let ms = restless(); ms > 0; ms = restless()) await new Promise((ok) => setTimeout(ok, ms + 1)); }

// ---------- what a file is called
export { sizeWords };
/** The mark of a file by its kind — as in the rooms */
export function iconOf(name: string): string { const k = kindOf(name); return k === 'sound' || k === 'video' ? 'play' : k === 'archive' || k === 'installer' ? 'archive' : k === 'picture' ? 'image' : k === 'page' ? 'globe' : 'fileText'; }
/** how much of pictures one answer may fetch by itself, those in its words and those of its tiles together: what is over it stands as a tile with an icon */
const PICTURES = 12 * 1024 * 1024;
/** the height a picture in the words has until it comes: a page of pictures without one were all of them on the screen (answerfiles.css) */
export const KEPT = 124;
/** A picture that is seen as a picture, and opens whole: one the core shows in place (cloudd api.rs `raster_type`). An .svg is as much a program as a picture — a kilobyte of it can draw a hundred thousand figures, and the page stands until it has —: an
 *  icon, and it is only downloaded */
const isDrawn = (f: { name: string; size: number }): boolean => f.size > 0 && f.size <= PICTURES && /^(?:png|jpe?g|gif|webp|avif|bmp)$/.test(endOf(f.name));
/** The folder of a file as the chat would say it: "out/ru"; the chat's own by its name; any other from home */
const folderOf = (path: string, dir: string, home: string): string => { const up = path.slice(0, path.lastIndexOf('/')); return home && up === home ? '~' : dir && up === dir ? last(dir) : dir && up.startsWith(`${dir}/`) ? up.slice(dir.length + 1) : home && up.startsWith(`${home}/`) ? `~${up.slice(home.length)}` : up || '/'; };

// ---------- the answer
/** A file under an answer: `gone` — it was there, and is not any more; `drawn` — its picture is seen; `where` — its folder, when another one there has the same name */
export type Tile = Found & { gone: boolean; drawn: boolean; where: string };
async function copy(text: string): Promise<void> {
  try { await navigator.clipboard.writeText(text); } catch { const a = document.createElement('textarea'); a.value = text; Object.assign(a.style, { position: 'fixed', opacity: '0' }); document.body.append(a); a.select(); try { document.execCommand('copy'); } catch { /* nothing more can be done */ } a.remove(); }
  toast(t('af.copied'));
}

/** Why a file did not come: the workspace does not answer, or its folder alone does not — asked of the folder of the chat, or he would be offered to start what runs */
async function whyNot({ ws, dir }: Place, path: string, e: unknown): Promise<void> {
  if (dir && path.slice(0, path.lastIndexOf('/')) !== dir && navigator.onLine !== false && !WS_DOWN.test(told(e))) try { await readAhead(ws, dir, Date.now(), { left: 1 }); return void toast(t('af.stuck'), 'bad'); } catch { /* it is the workspace */ }
  sayWhy(ws, e);
}
/** Downloads a file as it is now — it is given back —; `open` — a picture is opened whole, in a page of its own. It is asked of anew first: the browser says nothing of why a file did not come, and in a page of its own the core's answer would stand as
 *  it is. Then the browser takes it by itself, with its own word of how far it is — the bytes do not pass through the page —, and always as a file, whatever it is (`download=1`): nothing an agent wrote but a picture is opened at the address of the app.
 *  'gone' — there is no such file any more; null — it did not come: why is said */
export async function takeFile(at: Place, f: { path: string }, open = false): Promise<Found | 'gone' | null> {
  const { ws, dir, show } = at, up = upOf(ws); if (hurried(`${ws}:${f.path}:${open}`)) return null; if (up && up !== 'up') { sayDown(ws, up); return null; } let x: Found | null | undefined;
  try { x = await lookAt(ws, f.path, dir, Date.now()); silent.delete(ws); } catch (e) { await whyNot(at, f.path, e); return null; }
  if (!x || x.dir) { toast(t('af.gone'), 'bad'); return 'gone'; } const is = x; if (x.size > MAX_FILE) { if (show) show(x.path, false); else toast(t('af.big', { size: sizeWords(x.size) }), 'bad'); return is; }
  const go = () => { const a = document.createElement('a'); a.href = api.fsFileUrl(ws, is.path, !open); if (open) a.target = '_blank'; else a.download = is.name; a.rel = 'noopener'; document.body.append(a); a.click(); a.remove(); };
  // (a browser lets a page open another one only soon after a press: when the workspace was slow to answer, a new press is asked for)
  if (open && navigator.userActivation?.isActive === false) toast(shownName(is.name), 'info', { label: t('af.look'), run: go }); else go(); return is;
}

export class AnswerLook {
  /** the names, in the order of the words; `found` — by the same numbers: what is there, null — nothing is, undefined — not known */
  names = $state.raw<Name[]>([]); found = $state.raw<(Found | null | undefined)[]>([]);
  seen = $state(false);
  /** its turn as it stood at the last look; the look is over: what it has not told a press finds out */
  private turn = $state.raw<Turn>(NO_TURN); private over = $state(false);
  private lost = new SvelteSet<string>();
  private marks: HTMLElement[] = []; private looked = { at: 0, dir: '' }; private n = 0; private work = false;
  constructor(private readonly place: () => Place, private readonly told: () => Turn | null | undefined) {}
  private get at(): Place { return this.place(); }

  /** The words are drawn: the marks of the names are read from them. (Drawn anew — the language of the page changed — they are the same names) */
  drawn(root: HTMLElement): void {
    this.marks = [...root.querySelectorAll<HTMLElement>('[data-wf]')]; const names = this.marks.map(nameOf); if (JSON.stringify(names) === JSON.stringify(this.names)) return void this.paint();
    ++this.n; this.work = ofWork(names, root.textContent ?? ''); this.names = names; this.found = []; this.over = false; this.looked.at = 0; this.lost.clear();
  }

  /** What is there. `since` — files may have come to be until that moment: a listing read before it is not believed */
  async look(since = 0): Promise<void> {
    const { ws, dir } = this.at, now = Date.now(); if (!this.names.length || upOf(ws) !== 'up' || (silent.get(ws) ?? 0) > now) return;
    if (this.looked.at >= since && now - this.looked.at < KEEP && this.looked.dir === dir) return; this.looked = { at: now, dir };
    const mine = ++this.n, turn = this.told() ?? NO_TURN, so = new Map<number, Found | null | undefined>(); let all = false;
    const show = async (found: () => (Found | null | undefined)[], over: boolean) => { await still(); if (mine !== this.n || (all && !over)) return; this.turn = turn; this.found = found(); if (over) { this.over = true; this.lost.clear(); } };
    // (one folder that is slow — a mount that hangs — does not keep the report from him)
    const slow = setTimeout(() => void show(() => this.names.map((_, i) => (so.has(i) ? so.get(i) : this.found[i])), false), SLOW);
    try { const { found } = await this.find(turn, since, (i, f) => so.set(i, f)); all = true; silent.delete(ws); await show(() => found, true); }
    catch { silent.set(ws, Date.now() + PEACE); if (mine === this.n) this.looked.at = 0; } finally { clearTimeout(slow); }
  }
  /** By the numbers of the names: what each means (answerWhere.ts), null — nothing, undefined — not told: where the chat stands is not known yet, the look may not cost more, or — `bad` — a folder did not answer. The folder of the chat is asked first: most
   *  names begin in it, the wrong ones too, and when it does not answer the workspace does not: it throws, and nothing more is asked. One elsewhere that does not — a dead mount — leaves its own names alone untold */
  private async find(turn: Turn, since: number, tell?: (i: number, f: Found | null | undefined) => void, only?: number[]): Promise<{ found: (Found | null | undefined)[]; bad: unknown }> {
    const { ws, dir } = this.at, may = { left: ASKS }; let bad: unknown = null, good = 0; if (dir) await readAhead(ws, dir, since, may);
    const tried = async <T>(p: Promise<T>): Promise<T | undefined> => { try { const x = await p; good++; return x; } catch (e) { bad = e; return undefined; } };
    const disk = { at: (p: string) => tried(lookAt(ws, p, dir, since, may)), ahead: (d: string) => tried(readAhead(ws, d, since, may)), folders: async (d: string) => (await tried(foldersIn(ws, d, since, may))) ?? [] };
    const found = await whereTo<Found>(only ? this.names : this.names.slice(0, NAMES), dir, turn, disk, only, tell); if (bad && !dir && !good) throw bad; return { found, bad };
  }

  /** Until when the workspace, which did not answer, is left in peace (ms); 0 — it answers */
  get peace(): number { return silent.get(this.at.ws) ?? 0; }
  /** Nothing can be asked of the workspace now */
  private dark = $derived.by((): boolean => { const up = upOf(this.at.ws); return (up !== 'up' && up !== '') || !!this.peace; });
  /** What a name can do now: a file, a folder; `ask` — it is not known, and a press finds out; '' — it is a word as any other. A link of the answer's own is one from the beginning; where nothing can be asked, and where the look is over and has not told of
   *  it — thirty sources in thirty folders are more than one look may cost —, whatever is a file by its look may be pressed: the press finds out, or says why nothing comes. (Its look does not change then: nothing blinks) */
  private stateOf(i: number): 'file' | 'dir' | 'ask' | '' {
    const f = this.found[i], n = this.names[i]; if (f) return this.lost.has(f.path) ? '' : f.dir ? 'dir' : 'file'; if (f === null || !n) return '';
    return n.how === 'link' || (n.how !== 'image' && (this.dark || (this.over && !!this.at.dir)) && !doubtful(n.path) && (n.dir || kindOf(last(n.path)) !== 'other' || /^~?\/[^/]+\/./.test(n.path))) ? 'ask' : '';
  }
  /** The pictures the words show, and how much of what an answer may fetch by itself is left after them for its tiles */
  private inWords = $derived.by(() => { let left = PICTURES; const paths = new Set<string>(); this.found.forEach((f, i) => { if (f && !f.dir && this.names[i]?.how === 'image' && !paths.has(f.path) && isDrawn(f) && f.size <= left) { left -= f.size; paths.add(f.path); } }); return { paths, left }; });
  /** …the marks as they are now; gives back the pictures of the words that have just been sent for */
  paint(): HTMLImageElement[] {
    const { paths } = this.inWords, sent: HTMLImageElement[] = []; void this.names; this.marks.forEach((m, i) => {
      const s = this.stateOf(i), f = this.found[i]; if (f && m instanceof HTMLImageElement && !m.hasAttribute('src') && paths.has(f.path)) { m.loading = 'lazy'; m.decoding = 'async'; m.src = api.fsFileUrl(this.at.ws, f.path); sent.push(m); }
      // a name in plain words has begun earlier than its last one: "Report for December.pdf" — the mark takes them
      // in
      const n = this.names[i], whole = f && n.more?.find((p) => f.path.normalize().endsWith(`/${p.normalize()}`)), begins = whole ? whole.slice(0, whole.length - n.path.length) : '', before = m.previousSibling;
      if (begins && before instanceof Text && before.data.endsWith(begins) && m.dataset.whole === undefined) { before.data = before.data.slice(0, -begins.length); m.prepend(begins); m.dataset.whole = ''; }
      if (m.dataset.is === s) return; m.dataset.is = s;
      if (s) { m.setAttribute('role', 'button'); m.tabIndex = 0; m.setAttribute('aria-haspopup', 'menu'); if (f) m.title = shownName(f.path, 400); } else for (const a of ['role', 'tabindex', 'aria-haspopup']) m.removeAttribute(a);
    }); return sent;
  }

  /** Whose mark a press is meant for: the one under it, or — a finger is higher than a line of words — the nearest within its reach */
  markOf(e: MouseEvent): HTMLElement | null {
    const at = e.target as Element; let hit = at.closest<HTMLElement>('[data-wf]'); while (hit && !hit.dataset.is) hit = hit.parentElement?.closest<HTMLElement>('[data-wf]') ?? null; if (hit) return hit;
    if (!(e as PointerEvent).pointerType ? !touch() : (e as PointerEvent).pointerType !== 'touch') return null; if (menu.open || at.closest('a, button, summary, input, pre')) return null;
    let best: HTMLElement | null = null, near = 13;
    for (const m of this.marks) if (m.dataset.is) for (const r of m.getClientRects()) { const d = Math.hypot(Math.max(r.left - e.clientX, 0, e.clientX - r.right), Math.max(r.top - e.clientY, 0, e.clientY - r.bottom)); if (d < near) { near = d; best = m; } }
    return best;
  }
  /** A name is pressed: its menu; not known yet — it is found out first */
  async press(m: HTMLElement): Promise<void> {
    const i = this.marks.indexOf(m), n = this.names[i]; if (!n) return; const { ws } = this.at, up = upOf(ws); if (up && up !== 'up') return sayDown(ws, up); let f = this.found[i];
    if (!f) {
      let bad: unknown; try { const x = await this.find(this.told() ?? NO_TURN, Date.now(), undefined, [i]); f = x.found[i]; bad = x.bad; silent.delete(ws); } catch (e) { return sayWhy(ws, e); } if (f === undefined) return bad ? void toast(t('af.stuck'), 'bad') : sayDown(ws, 'silent');
      const all = [...this.found]; all.length = this.names.length; all[i] = f; this.found = all; if (!f) return void toast(t('af.none'), 'bad');
    }
    if (m.isConnected) this.menu(m, f);
  }
  menu(el: HTMLElement, f: Found): void {
    const { show } = this.at, big = f.size > MAX_FILE, items: MenuItem[] = [{ header: true, label: shownName(f.name) }];
    if (!f.dir) items.push({ icon: 'download', label: t('agents.filesDownload'), hint: big ? t('af.over') : sizeWords(f.size), disabled: big, on: () => void this.take(f) });
    if (show) items.push({ icon: 'folder', label: t('af.show'), on: () => show(f.path, f.dir) });
    items.push({ icon: 'copy', label: t('af.copy'), on: () => void copy(f.path) }); menu.show(el, items);
  }
  async take(f: Found, open = false): Promise<void> {
    const is = await takeFile(this.at, f, open); if (is === 'gone') this.lost.add(f.path); else if (is) this.found = this.found.map((y) => (y?.path === is.path ? is : y));
  }

  /** What stands under the answer (answerFiles.ts `handed`). `last` of a turn that goes on is not said yet: until it is over only what it has written is there */
  tiles = $derived.by((): Tile[] => {
    const by = new Map<string, Found & Seen>(), { dir, ws } = this.at, turn = this.turn, home = homeOf(ws), over = turn.till !== Infinity; let room = this.inWords.left;
    this.found.forEach((f, i) => {
      const n = this.names[i]; if (!f || f.dir || !n) return; const was = by.get(f.path), linked = n.how === 'link', drawn = n.how === 'image' && this.inWords.paths.has(f.path); if (was) { was.linked ||= linked; was.place &&= n.place; was.drawn ||= drawn; return; }
      const fixed = turn.fixed.includes(f.path), at = f.mtime * 1000;
      // (what a command wrote no call names: it is told by its time. A source by its time alone may have been only corrected)
      by.set(f.path, { ...f, linked, place: n.place, drawn, fixed, shelf: shelfOf(f.path, dir, home), made: turn.made.includes(f.path) || (!fixed && turn.from > 0 && at >= turn.from - 2000 && at <= turn.till + 2000 && isResult(f.name)) });
    });
    // (a later answer is read only for a file that would stand here, and only when it has the name: an hour of work has hundreds of them)
    const later = (f: Found & Seen) => turn.later.some((x, k) => { if (!x.includes(f.name) && !/%[\da-f]{2}/i.test(x)) return false; const names = namesIn(x); return givesWay(f, names, dir, over && k === turn.later.length - 1, ofWork(names, x)); });
    const list = handed([...by.values()], turn.last, this.work).filter((f) => !later(f));
    return list.map((f) => { const drawn = isDrawn(f) && f.size <= room; if (drawn) room -= f.size; return { ...f, gone: this.lost.has(f.path), drawn, where: list.some((x) => x !== f && x.name === f.name) ? folderOf(f.path, dir, home) : '' }; });
  });
}

/** One watcher for all: who of them is on the screen */
const eyes = new Map<Element, (yes: boolean) => void>(); let watcher: IntersectionObserver | undefined;
export function onScreen(el: Element, tell: (yes: boolean) => void): () => void {
  if (typeof IntersectionObserver !== 'function') { tell(true); return () => {}; }
  watcher ??= new IntersectionObserver((l) => { for (const e of l) eyes.get(e.target)?.(e.isIntersecting); }); eyes.set(el, tell); watcher.observe(el); return () => { eyes.delete(el); watcher?.unobserve(el); };
}
