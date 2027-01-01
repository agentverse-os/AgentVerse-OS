// Which file a name in an answer means. A name alone does not say it: a chat stands in home as often as not and works in a project under it, a bot tells of what
// its worker has made in a copy, and by the same name there may lie last week's report where the chat stands. So — by what the calls of the turn wrote, by the
// words of a worker, by the time of a file against the time of the turn. The rule alone, without the page;
// how the folders are read is told by whoever calls it (answerLook.svelte.ts).
import { doubtful, elsewhere, isResult, kindOf, last, pathsFor, placeOf, tidy, toldAlone, type Named, type Trail } from './answerFiles';
import type { Turn } from './turnFiles';

export interface There { path: string; name: string; dir: boolean; /** seconds */ mtime: number }
/** The workspace: what lies by a path (null — nothing; undefined — it is not told: its folder did not answer, or no more may be asked), a folder read before the names in it are asked for, the folders in a folder */
export interface Disk<F extends There> { at(path: string): Promise<F | null | undefined>; ahead(dir: string): Promise<unknown>; folders(dir: string): Promise<F[]> }

/** How a file stands to the turn: 2 — it was written in it, 1 — after it, 0 — before it. (The clocks of a file and of the feed differ by a second or two) */
export const when = (f: { mtime: number }, t: Pick<Turn, 'from' | 'till'>): 0 | 1 | 2 => (f.mtime * 1000 < t.from - 2000 ? 0 : f.mtime * 1000 <= t.till + 2000 ? 2 : 1);
/** where results are put; and the folders nobody looks for one in */
const OUT = /^(?:out|outputs?|dist|build|reports?|results?|exports?|artifacts)$/i, NOT = /^(?:\..*|node_modules|__pycache__|venv)$/;
/** for how many names of one answer it is searched further than where the chat stands */
const FAR = 150;

/** By the numbers of the names: the file each means; null — there is none; undefined — not told. `only` — these names alone, the others are what the answer says beside them; `tell` — each as soon as it is known, for who does not wait for the slowest.
 *  Of several files of one name it is — the first of these that is there: the one the calls of this turn have written; the one where the chat stands, when it was written in this turn; the one a worker tells of; any other written in this turn: the calls
 *  told of it, it lies where they ran, or a step deeper; one that this turn told of and that was made anew since; the one this turn has read, or said by its whole path — whatever its time: what is downloaded keeps the time it had —; the one where the
 *  chat stands; what the chat did before leads to. Of a source, and of a turn that has done nothing, no time says anything */
export async function whereTo<F extends There>(names: readonly Named[], dir: string, turn: Turn, disk: Disk<F>, only: readonly number[] = names.map((_, i) => i), tell: (i: number, f: F | null | undefined) => void = () => {}): Promise<(F | null | undefined)[]> {
  const found: (F | null | undefined)[] = names.map(() => undefined), end = (i: number, f: F | null | undefined) => { found[i] = f; tell(i, f); }, readings = (n: Named): string[] => [...(n.more ?? []), n.path];
  let all: Trail | undefined, own: Trail | undefined; const trail = () => (all ??= turn.trail()), mine = () => (own ??= turn.trail(true)), wrote = [...new Set([...turn.made, ...turn.fixed])], workers = turn.workers(), timed = turn.from > 0 && turn.worked;
  // one answer may name two files of one name: "Cleaned `data.csv`, the result — `out/data.csv`": the file `p` is said there by more of its path
  // …
  const said = (p: string, path: string) => names.some((m) => m.path.length > path.length && m.path.endsWith(`/${path}`) && (m.path === p || p.endsWith(`/${m.path.replace(/^~?\//, '')}`)));
  // … and the calls name the one where the chat stands too: `clean.py data.csv out/data.csv`
  const apart = (p: string, path: string) => said(p, path) && (mine().files.includes(placeOf({ path }, dir) ?? '') || toldAlone(path, mine().told));
  // the files this turn names by their whole path, in its calls and in its words
  const home = /^(?:\/home\/[^/]+|\/root)(?=\/|$)/.exec(dir)?.[0] ?? '~', named = (path: string) => [...new Set([...mine().files, ...[...pathsFor(path, mine().told), ...pathsFor(path, mine().said)].filter((p) => /^~?\//.test(p)).map((p) => tidy(p) ?? '')].map((p) => p.replace(/^~(?=\/)/, home)))];

  const left: { i: number; paths: string[]; fresh: boolean; here: F | null; read: F | null; see: (p: string | null) => Promise<F | null>; none: () => null | undefined }[] = [];
  await Promise.all(only.map(async (i) => {
    const n = names[i]; let dim = false; const none = () => (dim ? undefined : null);
    const see = async (p: string | null): Promise<F | null> => { if (!p) return null; const f = await disk.at(p); if (f === undefined) dim = true; return f && (f.dir || !n.dir) ? f : null; };
    if (/^~?\//.test(n.path)) return end(i, (await see(placeOf(n, dir))) ?? none()); if (!dir) return;
    const fresh = timed && isResult(n.path); let by = n.path, here: F | null = null, read: F | null = null;
    for (by of readings(n)) {
      const at = placeOf({ path: by }, dir), one = (l: readonly string[]) => { const x = l.filter((p) => p.endsWith(`/${by}`)); return x.length === 1 && x[0] !== at ? x[0] : null; }, w = one(wrote), r = w ? null : one(named(by));
      if (w && !apart(w, by)) { const f = await see(w); if (f) return end(i, f); }
      here = await see(at); if (r && !(here && toldAlone(by, mine().told)) && !(fresh && said(r, by))) read = await see(r); if (here || read) break;
    }
    if (here && (here.dir || (fresh && when(here, turn) === 2))) return end(i, here);
    // a worker names files from the folder he works in, often a copy of the chat's own: the newer of the two
    for (const w of workers) for (const path of readings(n)) {
      if (!w.text.includes(last(path))) continue;
      for (const p of [...pathsFor(path, w.text), path]) { const at = tidy(/^~?\//.test(p) ? p : `${w.dir}/${p}`), f = await see(at && placeOf({ path: at }, dir)); if (f && (!here || f.mtime > here.mtime)) return end(i, f); }
    }
    const near = read ?? here; if (near ? !fresh : (!n.path.includes('/') && kindOf(n.path) === 'other') || left.length >= FAR) return end(i, near ?? none());
    left.push({ i, paths: (near ? [by] : readings(n)).filter((p) => !doubtful(p)), fresh, here, read, see, none });
  }));
  if (!left.length) return found;

  // the folders the answer itself names
  const near = [...new Set([...found, ...left.map((x) => x.read ?? x.here)].flatMap((f) => (f ? [f.dir ? f.path : f.path.slice(0, f.path.lastIndexOf('/'))] : [])))].filter(Boolean).slice(0, 4), where = left.map((x) => x.paths.map((path) => ({ path, ...elsewhere({ path }, dir, trail(), near) })));
  const bases = [...new Set(where.flat().flatMap((w) => w.bases))].slice(0, 6); await Promise.all(bases.map((d) => disk.ahead(d)));
  await Promise.all(left.map(async ({ i, fresh, here, read, see, none }, k) => {
    let anew: F | null = null, other: F | null = null;
    for (const { path, paths } of where[k]) for (const p of paths) {
      if (p === here?.path || p === read?.path || apart(p, path)) continue; const f = await see(p); if (!f) continue; const w = fresh ? when(f, turn) : 2; if (w === 2) return end(i, f);
      if (w === 1 && !anew && elsewhere({ path }, dir, mine(), near).paths.includes(p)) anew = f;
      // (one the answer names besides by its whole path, and an old one, is not taken for the new one that is not found: "the new one — `report.pdf`, the former one —
      // `old/report.pdf`")
      if (w === 1 || !said(p, path)) other ??= f;
    }
    // the command was silent and the answer gives the name alone: it lies one step deeper, in a folder something has come to in this turn, or where results are put
    if (fresh) for (const { path } of where[k]) if (!path.includes('/')) {
      const deeper = (await Promise.all([dir, ...bases].slice(0, 3).map((d) => disk.folders(d)))).flat().filter((d) => !NOT.test(d.name) && (when(d, turn) === 2 || OUT.test(d.name))).slice(0, 4);
      for (const f of await Promise.all(deeper.map((d) => see(tidy(`${d.path}/${path}`))))) if (f && when(f, turn) === 2 && !apart(f.path, path)) return end(i, f);
    }
    end(i, anew ?? read ?? here ?? other ?? none());
  }));
  return found;
}
