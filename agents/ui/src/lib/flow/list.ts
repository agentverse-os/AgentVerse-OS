// The strip from top to bottom: the same tree — strip.ts — as lines one under another, each way of a fork a block of lines under its word. Nothing of the scheme
// is worked out here anew, and no place for a step is lost: every "+" of the strip stands here at the end of the line before it.
import { exitsOf, forth, hangs, keyOf, type Arrow, type Exit, type Graph } from './graph';
import { strip, type Item, type Track } from './strip';

/** Where a "+" puts a step: into these arrows, or behind an open end (open.svelte.ts `AddAt`). */
export type Put = { arrows: Arrow[] } | { from: string; exit: Exit };
/** `plus` — the place right behind the line. A step behind which ways part has none: each way has its own, at its word. */
export type Line =
  | { t: 'step'; id: string; plus: Put | null }
  | { t: 'ways'; of: string; ways: Way[] }
  | { t: 'then'; of: string; all: number; plus: Put | null }   // what stands under it comes after the ways: "after the fork" — whichever was taken, `all` 0 —, "when both are ready" — so many of them were gone together
  | { t: 'on'; id: string; down: boolean; plus: Put | null }   // "next — '…'": that step stands elsewhere in the list, below — behind the fork this way stands in, most often — or above
  | { t: 'back'; a: Arrow; plus: Put | null }                  // "↺ back to '…'": what stands behind it comes after the circle
  | { t: 'end' };                                              // "this is the end"
/** One way. `exit` — the answer; an ordinary step has none, and goes them all: `n` — which `of` its ways it is, 0 — a message that only hangs on the step
("alongside"), the chain goes on without it. */
export interface Way { key: string; exit: Exit; n: number; of: number; plus: Put | null; lines: Line[] }
export interface List { lines: Line[]; loose: Line[][] }

export function listOf(all: Graph): List {
  const g = forth(all); const kind = new Map(g.steps.map((s) => [s.id, s.kind])), goes = new Set(g.arrows.map((a) => a.from)), s = strip(all);
  /** the place before an item of the strip: what the "+" there stands for */
  const before = (i: Item): Put | null => (i.t === 'end' ? { from: i.from, exit: i.exit } : i.t !== 'fork' && i.in.length ? { arrows: i.in } : null);
  const aside = (x: Track): boolean => { const i = x.row[0]; return x.row.length === 1 && i.t === 'step' && hangs(g, i.id); };
  /** The ways of a fork: the messages that hang beside the chain first — the way that stands last is long, and nobody would look for them behind it. */
  const parted = (tracks: readonly Track[]) => { const main = tracks.filter((x) => !aside(x)); return main.length ? { main, side: tracks.filter(aside) } : { main: tracks, side: [] }; };
  /** The place right behind a line that has something behind it. Where ways part each has its own, at its word — but a chain with only messages beside it goes on: its place stands over them. */
  const behind = (next: Item): Put | null => { if (next.t !== 'fork') return before(next); const { main, side } = parted(next.tracks); return main.length === 1 && side.length ? before(main[0].row[0]) : null; };
  /** `tail` — the place at the end of the row, before the bracket closes; `more` — something stands below, after a fork around this row: a way that ends for good says so, or it would seem to go on there */
  function lines(row: readonly Item[], tail: { arrows: Arrow[] } | null, more: boolean): Line[] {
    return row.flatMap((i, n): Line[] => {
      const next = row[n + 1] as Item | undefined, open = (id: string): Put | null => (exitsOf(kind.get(id)!).length === 1 && !goes.has(id) ? { from: id, exit: '' } : null);
      // (behind an ordinary step the chain goes on, or ends, after the circle; at an answer it is the whole way)
      if (i.t === 'back') return [{ t: 'back', a: i.a, plus: next ? behind(next) : n ? tail ?? open(i.a.from) : null }, ...(n && !next && more && !goes.has(i.a.from) ? [{ t: 'end' } as Line] : [])];
      if (i.t === 'on') return [{ t: 'on', id: i.id, down: false, plus: null }]; if (i.t === 'after') return [{ t: 'on', id: i.in[0].to, down: false, plus: null }]; if (i.t === 'end') return [{ t: 'end' }];
      if (i.t === 'step') {
        return [{ t: 'step', id: i.id, plus: next ? behind(next) : tail ?? open(i.id) }, ...(!next && more && !goes.has(i.id) ? [{ t: 'end' } as Line] : [])];
      }
      const { main, side } = parted(i.tracks), below = more || !!next, way = (x: Track, n: number, m: boolean): Way => { const a = x.row[0]; return { key: 'in' in a && a.in[0] ? keyOf(a.in[0]) : `${i.of}|${x.exit}`, exit: x.exit, n, of: main.length, plus: before(a), lines: lines(x.row, x.out.length ? { arrows: x.out } : null, m) }; };
      return [
        ...(side.length ? [{ t: 'ways', of: i.of, ways: side.map((x) => way(x, 0, false)) } as Line] : []),
        // (a chain with a message beside it is still one chain: it goes on where it stood)
        ...(side.length && main.length === 1 ? lines(main[0].row, null, below) : [{ t: 'ways', of: i.of, ways: main.map((x, k) => way(x, k + 1, below)) } as Line]),
        ...(next ? [{ t: 'then', of: i.of, all: kind.get(i.of) === 'condition' ? 0 : main.length, plus: before(next) } as Line] : tail ? [{ t: 'on', id: tail.arrows[0].to, down: false, plus: tail } as Line] : []),
      ];
    });
  }
  const list = { lines: lines(s.row, null, false), loose: s.loose.map((r) => lines(r, null, false)) };
  // (what a line leads to stands below it when it has not been met yet)
  const met = new Set<string>(), walk = (l: Line[]) => { for (const x of l) if (x.t === 'step') met.add(x.id); else if (x.t === 'on') x.down = !met.has(x.id); else if (x.t === 'ways') x.ways.forEach((w) => walk(w.lines)); };
  walk(list.lines); list.loose.forEach(walk); return list;
}

/** Every step that stands in these lines, whatever way it is in. */
export const within = (l: readonly Line[]): string[] => l.flatMap((x) => (x.t === 'step' ? [x.id] : x.t === 'ways' ? x.ways.flatMap((w) => within(w.lines)) : []));
/** The list in one line, for a check: `S+ A Q {yes+: X | no+: B+ M+ C+}`; `+` — a "+" stands at the end of the line, `~` — a message beside the chain, `;` — "after the fork". */
export function said(l: readonly Line[]): string {
  const p = (x: { plus: Put | null }) => (x.plus ? '+' : '');
  return l.map((x) => (x.t === 'step' ? `${x.id}${p(x)}` : x.t === 'on' ? `on(${x.id})${p(x)}` : x.t === 'back' ? `back(${x.a.to})${p(x)}` : x.t === 'end' ? 'end' : x.t === 'then' ? `;${p(x)}` : `{${x.ways.map((w) => `${w.exit || w.n || '~'}${p(w)}: ${said(w.lines)}`).join(' | ')}}`)).join(' ');
}
/** Every place the list has a "+" at (the check of the list: the same as on the strip). */
export function puts(l: readonly Line[]): Put[] {
  return l.flatMap((x) => (x.t === 'ways' ? x.ways.flatMap((w) => [...(w.plus ? [w.plus] : []), ...puts(w.lines)]) : 'plus' in x && x.plus ? [x.plus] : []));
}
