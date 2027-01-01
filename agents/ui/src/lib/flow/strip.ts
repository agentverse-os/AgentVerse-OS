// The strip of a phone: any scheme as rows of cards and tracks. Nothing is lost: every arrow is a neighbour, the closing of a fork or a word — an arrow back
// stands as one behind the step it leaves ("↺ back to '…'"), and the rest is laid as if it were not there.
import { columns } from './arrange';
import { backs, forth, hangs, keyOf, out, type Arrow, type Exit, type Graph } from './graph';

/** `in` — the arrows that lead to the item from the left: into them "+" puts a step. */
export type Item =
  | { t: 'step'; id: string; in: Arrow[] }
  | { t: 'fork'; of: string; tracks: Track[]; /** the step where the ways meet, written right behind the fork; null — the bracket stays open */ meet: string | null }
  | { t: 'on'; id: string; in: Arrow[] }       // "next — '…'": that step stands elsewhere on the strip
  | { t: 'after'; in: Arrow[] }                // "goes on after the fork"
  | { t: 'back'; a: Arrow; in: Arrow[] }       // "↺ back to '…'": behind an ordinary step, and what stands behind that comes after the circle; as the whole way of an answer
  | { t: 'end'; from: string; exit: Exit };    // "this is the end": an answer with no arrow
/** `out` — the arrows from the end of the row into the closing bracket; `joins` — the line of the track goes on to it: only when the way itself comes to the meeting step. One that ends with an
 *  open fork says in words where it goes: a line would be an arrow that is not there. */
export interface Track { exit: Exit; row: Item[]; out: Arrow[]; joins: boolean }
export interface Strip { row: Item[]; loose: Item[][] }

export function strip(all: Graph): Strip {
  const g = forth(all), rings = backs(all), back = (a: Arrow): Item => ({ t: 'back', a, in: [a] }); const col = columns(g); const place = new Map(g.steps.map((s, i) => [s.id, i])); const cond = new Set(g.steps.filter((s) => s.kind === 'condition').map((s) => s.id));
  const done = new Set<string>(); const came = new Map<string, Arrow[]>(); const known = new Map<string, Set<string>>();
  /** the step and all that comes after it */
  const from = (id: string): Set<string> => { const r = known.get(id); if (r) return r; const s = new Set([id]); for (const a of out(g, id)) for (const x of from(a.to)) s.add(x); known.set(id, s); return s; };
  /** the nearest step all these ways come to: not one that stands already, not one past the meeting step of a fork around */
  const meeting = (ways: Arrow[], stops: string[]): string | null => (ways.length < 2 ? null
    : [...from(ways[0].to)].filter((id) => !done.has(id) && ways.every((a) => from(a.to).has(id)) && !stops.some((s) => s !== id && from(s).has(id)))
      .sort((a, b) => col.get(a)! - col.get(b)! || place.get(a)! - place.get(b)!)[0] ?? null);
  /** Writes the row from step `id` on; stops before a meeting step and gives back the arrows it stopped with. */
  function write(id: string, ins: Arrow[], stops: string[], row: Item[]): Arrow[] {
    for (;;) {
      if (stops.includes(id)) { came.set(id, [...(came.get(id) ?? []), ...ins]); return ins; }
      if (done.has(id)) { row.push({ t: 'on', id, in: ins }); return []; }
      done.add(id); row.push({ t: 'step', id, in: ins }); if (!cond.has(id)) for (const a of rings) if (a.from === id) row.push(back(a));
      const ways = out(g, id); if (!cond.has(id) && ways.length < 2) { if (!ways.length) return []; ins = ways; id = ways[0].to; continue; }
      const of = id;
      type Head = { exit: Exit; a: Arrow | null; ring?: Arrow };
      const heads: Head[] = cond.has(of)
        ? (['yes', 'no'] as Exit[]).flatMap((exit): Head[] => { const w = ways.filter((a) => a.exit === exit), r = rings.filter((a) => a.from === of && a.exit === exit); return w.length || r.length ? [...w.map((a): Head => ({ exit, a })), ...r.map((ring): Head => ({ exit, a: null, ring }))] : [{ exit, a: null }]; })
        : [...ways].sort((p, q) => Number(hangs(g, p.to)) - Number(hangs(g, q.to))).map((a) => ({ exit: '' as Exit, a }));
      const meet = meeting(heads.flatMap((h) => (h.a && !hangs(g, h.a.to) ? [h.a] : [])), stops); const inner = meet && !stops.includes(meet) ? [...stops, meet] : stops;
      const tracks = heads.map(({ exit, a, ring }): Track => {
        const r: Item[] = []; if (ring) return { exit, row: [back(ring)], out: [], joins: false }; if (!a) return { exit, row: [{ t: 'end', from: of, exit }], out: [], joins: false };
        const w = write(a.to, [a], inner, r), mine = !!w.length && w[0].to === meet;
        // (a way that goes straight to the meeting step has words in place of a card; one that goes on past this fork names the step)
        if (w.length && !mine) r.push({ t: 'on', id: w[0].to, in: w }); else if (mine && !r.length) r.push({ t: 'after', in: w });
        return { exit, row: r, out: mine && r[0].t !== 'after' ? w : [], joins: mine };
      });
      row.push({ t: 'fork', of, tracks, meet }); if (!meet) return [];
      if (stops.includes(meet)) return tracks.flatMap((t) => (t.out.length ? t.out : t.row[0]?.t === 'after' ? t.row[0].in : []));
      ins = came.get(meet) ?? []; id = meet;
    }
  }
  const row: Item[] = []; const loose: Item[][] = [];
  const start = g.steps.find((s) => s.kind === 'start'); if (start) write(start.id, [], [], row);
  // what no way from "Start" comes to: from each step nothing leads to, then whatever is left
  for (const s of [...g.steps.filter((x) => !g.arrows.some((a) => a.to === x.id)), ...g.steps]) if (!done.has(s.id)) { const r: Item[] = []; write(s.id, [], [], r); loose.push(r); }
  return { row, loose };
}

/** Every arrow the strip shows — the same as the scheme's (the check of the strip). */
export function shown(s: Strip): string[] {
  const all: string[] = [];
  const walk = (row: Item[]) => { for (const i of row) { if (i.t === 'step' || i.t === 'on' || i.t === 'after' || i.t === 'back') all.push(...i.in.map(keyOf)); if (i.t === 'fork') for (const t of i.tracks) { all.push(...t.out.map(keyOf)); walk(t.row); } } };
  walk(s.row); s.loose.forEach(walk); return [...new Set(all)];
}
/** The strip in one line, for a check: `S A Q{yes: P | no: end >`; `}` closes the bracket, `>` leaves it open. */
export function line(row: Item[]): string {
  return row.map((i) => (i.t === 'step' ? i.id : i.t === 'on' ? `on(${i.id})` : i.t === 'after' ? 'after' : i.t === 'back' ? `back(${i.a.to})` : i.t === 'end' ? 'end' : `{${i.tracks.map((t) => `${t.exit || '-'}: ${line(t.row)}`).join(' | ')}${i.meet ? '}' : ' >'}`)).join(' ');
}
