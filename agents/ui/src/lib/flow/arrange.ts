// Where the cards stand when the owner has not placed them: columns left to right, "Start" at 0,0, "yes" above "no".
import { backs, forth, hangs, keyOf, out, ringOf, type Exit, type Graph } from './graph';

export const CARD_W = 240, LINE_H = 24, GAP_X = 72, GAP_Y = 40, PART_GAP = 96, LANE_H = 24;
/** a line's own place and a sending beside a chain give way to the cards of the chain */
const LIGHT = 0.001;
export interface Point { x: number; y: number }
export interface Layout { at: Map<string, Point>; /** of an arrow that passes columns: the height of its line in each of them */ lanes: Map<string, Point[]> }
type Node = { id: string; h: number; col: number; via?: string; next: { id: string; exit: Exit }[]; prev: string[]; w: number; c: number };

/** The column of every step: one more than the last of those before it. A step nothing leads to stands one column before the first it leads to. */
export function columns(all: Graph): Map<string, number> {
  const g = forth(all); const col = new Map<string, number>(); const ins = new Map(g.steps.map((s) => [s.id, g.arrows.filter((a) => a.to === s.id)]));
  const of = (id: string): number => { const k = col.get(id); if (k !== undefined) return k; const v = ins.get(id)!.reduce((m, a) => Math.max(m, of(a.from) + 1), 0); col.set(id, v); return v; };
  for (const s of g.steps) of(s.id);
  for (const s of g.steps) if (s.kind !== 'start' && !ins.get(s.id)!.length) { const n = out(g, s.id).map((a) => col.get(a.to)!); if (n.length) col.set(s.id, Math.max(0, Math.min(...n) - 1)); }
  return col;
}

/** The parts not joined by any arrow: "Start"'s first, then in the order of the scheme. */
export function parts(g: Graph): string[][] {
  const up = new Map(g.steps.map((s) => [s.id, s.id])); const root = (x: string): string => (up.get(x) === x ? x : root(up.get(x)!));
  for (const a of g.arrows) up.set(root(a.from), root(a.to));
  const by = new Map<string, string[]>(); for (const s of g.steps) { const r = root(s.id); by.set(r, [...(by.get(r) ?? []), s.id]); }
  const start = g.steps.find((s) => s.kind === 'start')?.id; return [...by.values()].sort((a, b) => Number(b.includes(start!)) - Number(a.includes(start!)));
}

/** Heights near the wished ones, in order, at least `gap` apart, moved as little as can be: those that collide share the shift, the heavy ones less of it. */
export function settle(wish: number[], size: number[], weight: number[], gap: number): number[] {
  const off: number[] = [0]; for (let i = 1; i < wish.length; i++) off.push(off[i - 1] + size[i - 1] / 2 + gap + size[i] / 2);
  const blocks: { v: number; w: number; n: number }[] = [];
  wish.forEach((d, i) => { blocks.push({ v: d - off[i], w: weight[i], n: 1 }); while (blocks.length > 1 && blocks.at(-2)!.v > blocks.at(-1)!.v) { const b = blocks.pop()!, a = blocks.pop()!; blocks.push({ v: (a.v * a.w + b.v * b.w) / (a.w + b.w), w: a.w + b.w, n: a.n + b.n }); } });
  return blocks.flatMap((b) => Array(b.n).fill(b.v)).map((v, i) => v + off[i]);
}

function part(g: Graph, ids: string[], height: (id: string) => number, col: Map<string, number>): Node[] {
  // a line that passes columns gets a thin place of its own in each, so it goes between the cards and not behind them
  const nodes = new Map<string, Node>(); const mine = new Set(ids);
  for (const s of g.steps) if (mine.has(s.id)) nodes.set(s.id, { id: s.id, h: height(s.id) + LINE_H, col: col.get(s.id)!, next: [], prev: [], w: s.kind === 'start' ? 1e6 : hangs(g, s.id) ? LIGHT : 1, c: 0 });
  for (const s of g.steps) if (mine.has(s.id)) for (const a of out(g, s.id)) {
    let at = nodes.get(s.id)!; const end = nodes.get(a.to)!;
    for (let c = at.col + 1; c < end.col; c++) { const v: Node = { id: `${keyOf(a)}@${c}`, via: keyOf(a), h: LANE_H, col: c, next: [], prev: [at.id], w: LIGHT, c: 0 }; nodes.set(v.id, v); at.next.push({ id: v.id, exit: a.exit }); at = v; }
    at.next.push({ id: end.id, exit: at.via ? '' : a.exit }); end.prev.push(at.id);
  }
  // the order: a walk from the left, the last way first, read backwards — a way stands whole above the next one, a sending beside a chain below it
  const seen = new Set<string>(); const post: string[] = [];
  const low = (n: string) => Number(nodes.get(n)!.w < 1 && !nodes.get(n)!.via);
  const visit = (id: string) => { if (seen.has(id)) return; seen.add(id); const n = [...nodes.get(id)!.next].map((x, i) => ({ x, i })).sort((p, q) => low(p.x.id) - low(q.x.id) || p.i - q.i).map((e) => e.x); for (const x of n.reverse()) visit(x.id); post.push(id); };
  const roots = [...nodes.values()].filter((n) => !n.prev.length).sort((a, b) => b.w - a.w); for (const r of [...roots].reverse()) visit(r.id);
  const rank = new Map(post.reverse().map((id, i) => [id, i]));
  /** the last step every way to a node goes through (`parted`, by node) — and the nearest one two nodes share */
  const parted = new Map<string, string | null>();
  const above = (x: string | null): string[] => { const l: string[] = []; for (let y = x; y; y = parted.get(y) ?? null) l.push(y); return l; };
  const common = (a: string, b: string) => { const l = new Set(above(a)); return above(b).find((x) => l.has(x)) ?? null; };
  const cols: Node[][] = []; for (const n of nodes.values()) (cols[n.col] ??= []).push(n);
  for (const list of cols) {
    if (!list) continue; const here = new Set(list.map((n) => n.id)); const under = new Map<string, Set<string>>();
    // "yes" above "no", always: what a condition has under "no" waits for all it has under "yes"
    for (const n of nodes.values()) for (const y of n.next) if (y.exit === 'yes' && here.has(y.id)) for (const o of n.next) if (o.exit === 'no' && o.id !== y.id && here.has(o.id)) under.set(o.id, (under.get(o.id) ?? new Set()).add(y.id));
    const left = [...list].sort((a, b) => rank.get(a.id)! - rank.get(b.id)!); list.length = 0;
    while (left.length) { const i = Math.max(0, left.findIndex((n) => ![...(under.get(n.id) ?? [])].some((y) => left.some((m) => m.id === y)))); list.push(...left.splice(i, 1)); }
    // a card stands level with the one before it; where ways meet — level with the step they parted at, so a fork comes back to its axis
    const wish = list.map((n) => { const m = n.prev.length > 1 ? n.prev.reduce<string | null>((a, b) => (a === null ? null : common(a, b)), n.prev[0]) : n.prev[0] ?? null; parted.set(n.id, m); return m ? nodes.get(m)!.c : n.prev.reduce((s, x) => s + nodes.get(x)!.c / n.prev.length, 0); });
    // (a step nothing leads to: under the others of its column)
    list.forEach((n, i) => { if (!n.prev.length && n.w < 1e6) wish[i] = Math.max(...wish) + n.h; });
    const c = settle(wish, list.map((n) => n.h), list.map((n) => n.w), GAP_Y); list.forEach((n, i) => (n.c = c[i]));
  }
  return [...nodes.values()];
}

/** So much lower than the cards it goes round an arrow back runs, and so far one circle under another. */
export const RING_GAP = 36, RING_STEP = 30;
/** The heights the arrows back run at, by their keys: below every card that is joined to the circle and stands over the way there, the small circles above the large ones. */
export function ringLevels(g: Graph, at: ReadonlyMap<string, Point>, height: (id: string) => number): Map<string, number> {
  const out_ = new Map<string, number>(), l = backs(g); if (!l.length) return out_; const with_ = new Map(parts(forth(g)).flatMap((ids) => ids.map((id) => [id, ids]))), done: { x0: number; x1: number; y: number }[] = [];
  for (const { a } of l.map((a) => ({ a, n: ringOf(g, a).size })).sort((p, q) => p.n - q.n)) {
    const p = at.get(a.from), q = at.get(a.to); if (!p || !q) continue; const x0 = Math.min(q.x, p.x) - 30, x1 = Math.max(p.x, q.x) + CARD_W + 30;
    let y = Math.max(...(with_.get(a.from) ?? [a.from]).flatMap((id) => { const c = at.get(id); return c && c.x < x1 && x0 < c.x + CARD_W ? [c.y + height(id)] : []; })) + RING_GAP;
    // (down past each line that is there, once, from the upper one to the lower one: while the cards slide their places are no whole numbers, and `y + RING_STEP - y` may be less than RING_STEP — whoever looks again until nothing is too near may look for ever)
    for (const o of done.filter((o) => o.x0 < x1 && x0 < o.x1).sort((p, q) => p.y - q.y)) if (Math.abs(o.y - y) < RING_STEP) y = o.y + RING_STEP;
    done.push({ x0, x1, y }); out_.set(keyOf(a), Math.round(y));
  }
  return out_;
}
export function arrange(all: Graph, height: (id: string) => number): Layout {
  const g = forth(all), rings = backs(all); const at = new Map<string, Point>(), lanes = new Map<string, Point[]>(); const col = columns(g); let floor: number | null = null; const alone: string[] = [];
  for (const ids of parts(g)) {
    if (ids.length === 1 && floor !== null) { alone.push(ids[0]); continue; }
    const nodes = part(g, ids, height, col); const x0 = Math.min(...nodes.map((n) => n.col)); const top = Math.min(...nodes.map((n) => n.c - n.h / 2)), end = Math.max(...nodes.map((n) => n.c + n.h / 2));
    const dy: number = floor === null ? 0 : floor + PART_GAP - top; const dx = floor === null ? 0 : x0;
    for (const n of nodes) {
      const x = (n.col - dx) * (CARD_W + GAP_X);
      // (a card's own box: under its line; whole pixels, not the grid — the grid would bend the straight lines)
      if (n.via) lanes.set(n.via, [...(lanes.get(n.via) ?? []), { x, y: Math.round(n.c + dy + LINE_H / 2) }]); else at.set(n.id, { x, y: Math.round(n.c + dy - n.h / 2 + LINE_H) });
    }
    // (the arrows back run below their cards: what stands under them leaves room for that)
    const round = rings.filter((a) => ids.includes(a.from)).length; floor = end + dy + (round ? RING_GAP + (round - 1) * RING_STEP : 0);
  }
  // the ones without any arrow: a row of four at the bottom
  for (let i = 0; i < alone.length; i += 4) { const row = alone.slice(i, i + 4); const y: number = floor! + (i ? GAP_Y : PART_GAP) + LINE_H; row.forEach((id, k) => at.set(id, { x: k * (CARD_W + GAP_X), y })); floor = y + Math.max(...row.map(height)); }
  // "Start" does not move, whatever is added: the middle of its card is height 0
  const s = g.steps.find((x) => x.kind === 'start'); const p = s && at.get(s.id); if (p) { const d = p.y + height(s!.id) / 2; if (d) { const m = (q: Point) => ({ x: q.x, y: Math.round(q.y - d) }); for (const [k, v] of at) at.set(k, m(v)); for (const [k, v] of lanes) lanes.set(k, v.map(m)); } }
  return { at, lanes };
}
