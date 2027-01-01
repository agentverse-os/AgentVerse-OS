// What lies in the folders of a workspace, for whoever has to know of one file whether it is there (the files an answer names). One request for a folder, kept for
// a while, however many ask of it at once; four at a time. A path is looked for from above: a folder already known not to have the next step of it answers without
// a request, and of one that lies nowhere near the chat the root is asked first — `/users/new` of a talk about a site costs no more than that.
import { api, HttpError, told } from './api';
import { ADAPTER_SAID } from './i18n/said';

export interface Entry { name: string; dir: boolean; size: number; mtime: number }
/** A file or a folder that is there: `path` is absolute and as the workspace spells it */
export interface Found extends Entry { path: string }
/** `names` null — there is no such folder, or the workspace does not let it be read */
interface Folder { at: number; path: string; names: Map<string, Entry> | null }

/** how long what a folder holds is believed, ms */
export const KEEP = 60_000;
const ROOT_KEEP = 600_000, MOST = 80, AT_ONCE = 4;
const kept = new Map<string, Folder>(), asked = new Map<string, { at: number; p: Promise<Folder> }>(), homes = new Map<string, string>();
const key = (ws: string, dir: string) => `${ws}\n${dir}`;
/** the home of the workspace, once a folder of it was read */
export const homeOf = (ws: string): string => homes.get(ws) ?? '';

let busy = 0; const line: (() => void)[] = [];
async function turn<T>(go: () => Promise<T>): Promise<T> { if (busy >= AT_ONCE) await new Promise<void>((ok) => line.push(ok)); busy++; try { return await go(); } finally { busy--; line.shift()?.(); } }

/** the adapter itself said no — there is no such folder, it is a file, there is no right to it, its disk does not answer (a dead mount: `500 — …: Stale file handle`), there is too much in it —: the workspace is awake, and nothing more is to be asked of the
 *  folder. Anything else (stopped, silent, no network) says nothing of it */
const saidNo = (e: unknown) => e instanceof HttpError && ADAPTER_SAID.test(told(e));

function folder(ws: string, dir: string, since: number): Promise<Folder> {
  const k = key(ws, dir), was = kept.get(k), now = Date.now(); if (was && fresh(was, dir, since, now)) return Promise.resolve(was);
  const on = asked.get(k); if (on && on.at >= since) return on.p;
  const p = turn(async () => {
    const at = Date.now(); let f: Folder;
    try {
      const l = await api.fsList(ws, dir, { retries: 1, timeoutMs: 12_000 }); if (l.home) homes.set(ws, l.home);
      // (a name may be kept in the other of the two forms of its letters — the Russian letter short i as one sign or as two — than
      // the one it is written in)
      f = { at, path: l.path, names: new Map(l.entries.map((e) => [e.name.normalize(), { name: e.name, dir: e.kind === 'dir', size: e.size, mtime: e.mtime }])) };
    } catch (e) { if (!saidNo(e)) throw e; f = { at, path: dir, names: null }; }
    // (`~/out` is told by its whole path too: whoever names it so does not ask again)
    for (const d of new Set([k, key(ws, f.path)])) { kept.delete(d); kept.set(d, f); } for (const old of kept.keys()) { if (kept.size <= MOST) break; kept.delete(old); }
    return f;
  }).finally(() => { if (asked.get(k)?.p === p) asked.delete(k); });
  asked.set(k, { at: now, p }); return p;
}
/** `since` — what is asked of came to be at that moment: a listing read before it does not know of it */
const fresh = (f: Folder, dir: string, since: number, now: number) => dir === '/' ? now - f.at < ROOT_KEEP : f.at >= since && now - f.at < KEEP;
/** how many requests a look may still cost: a folder that is known, or asked of already, costs none */
export interface May { left: number }
function read(ws: string, d: string, since: number, may: May): Promise<Folder> | null {
  const f = kept.get(key(ws, d)); if (!(f && fresh(f, d, since, Date.now())) && !asked.has(key(ws, d)) && may.left-- <= 0) return null; return folder(ws, d, since);
}

/** A path of the workspace — `/…` or `~/…` —: what is there; null — nothing. Throws when the workspace does not answer. `chat` — the folder of the chat: what lies under it, or under home, is asked of at once; `may` — how many requests this look may still cost
 *  (no more of them, and it is not known: undefined) */
export async function lookAt(ws: string, path: string, chat: string, since = 0, may: May = { left: Infinity }): Promise<Found | null | undefined> {
  const home = homeOf(ws), p = home && path.startsWith('~/') ? `${home}/${path.slice(2)}` : path;
  const cut = p.lastIndexOf('/'), dir = p.slice(0, cut) || '/', name = p.slice(cut + 1).normalize();
  const steps = dir.split('/').filter((s) => s && s !== '~'), root = p.startsWith('~') ? '~' : '';
  // from the nearest folder known: has it the next step?
  let known = false;
  for (let i = steps.length - 1; i >= 0; i--) {
    const d = `${root}/${steps.slice(0, i).join('/')}`, f = kept.get(key(ws, d === '~/' ? '~' : d)); if (!f || !fresh(f, d, since, Date.now())) continue;
    if (!f.names?.get(steps[i].normalize())?.dir) return null; known = true; break;
  }
  if (!known && !root && steps.length && ![home, chat].some((n) => n && (dir === n || dir.startsWith(`${n}/`)))) { const top = await read(ws, '/', since, may); if (!top) return undefined; if (!top.names?.get(steps[0].normalize())?.dir) return null; }
  const f = await read(ws, dir, since, may); if (!f) return undefined; const e = f.names?.get(name); return e ? foundIn(f, e) : null;
}
const foundIn = (f: Folder, e: Entry): Found => ({ ...e, path: `${f.path === '/' ? '' : f.path}/${e.name}` });
/** The folder of the chat is read ahead of those under it: a name that begins in a folder that is not there costs nothing then */
export const readAhead = async (ws: string, dir: string, since: number, may: May): Promise<void> => { await read(ws, dir, since, may); };
/** The folders that lie in a folder */
export const foldersIn = async (ws: string, dir: string, since: number, may: May): Promise<Found[]> => { const f = await read(ws, dir, since, may); return f ? [...(f.names?.values() ?? [])].filter((e) => e.dir).map((e) => foundIn(f, e)) : []; };
