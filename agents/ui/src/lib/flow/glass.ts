// The canvas in numbers: the world and the glass, lines, snapping, the edge, a free place. `k` — the zoom; "world" — px at 100 %.
import { CARD_W, columns, GAP_X, GAP_Y, LINE_H } from './arrange';
import { forth, type Graph } from './graph';
export interface Pt { x: number; y: number }
export interface Box extends Pt { w: number; h: number }
export interface View { x: number; y: number; k: number }
export const K_MIN = 0.25, K_MAX = 2, STEPS = [0.25, 0.35, 0.5, 0.65, 0.8, 1, 1.25, 1.5, 2];
const clamp = (v: number, lo: number, hi: number) => Math.min(hi, Math.max(lo, v));
export const toWorld = (v: View, p: Pt): Pt => ({ x: (p.x - v.x) / v.k, y: (p.y - v.y) / v.k });
export const toGlass = (v: View, p: Pt): Pt => ({ x: p.x * v.k + v.x, y: p.y * v.k + v.y });
/** Nearer or farther with the point `p` of the glass standing still. */
export const zoomAt = (v: View, p: Pt, k: number): View => { const n = clamp(k, K_MIN, K_MAX), w = toWorld(v, p); return { k: n, x: p.x - w.x * n, y: p.y - w.y * n }; };
export const nextStep = (k: number, dir: 1 | -1) => (dir > 0 ? STEPS.find((s) => s > k + 0.005) ?? K_MAX : [...STEPS].reverse().find((s) => s < k - 0.005) ?? K_MIN);
export const around = (l: Box[]): Box => { const x = Math.min(...l.map((b) => b.x)), y = Math.min(...l.map((b) => b.y)); return { x, y, w: Math.max(...l.map((b) => b.x + b.w)) - x, h: Math.max(...l.map((b) => b.y + b.h)) - y }; };
/** All of `all` inside `room` (a box of the glass free of bars), never nearer than 100 %. What does not fit even at `floor` shows `first`: at the left edge
 *  when it is the beginning, else in the middle. */
export function fit(all: Box, room: Box, floor: number, first: Box, middle = false): View {
  const k = clamp(Math.min(room.w / all.w, room.h / all.h), floor, 1);
  const one = (lo: number, size: number, at: number, len: number, f: number, fl: number, start: boolean) => (size * k <= len + 0.5 ? at + (len - size * k) / 2 - lo * k : clamp(start ? at - f * k : at + len / 2 - (f + fl / 2) * k, at + len - (lo + size) * k, at - lo * k));
  return { k, x: one(all.x, all.w, room.x, room.w, first.x, first.w, !middle), y: one(all.y, all.h, room.y, room.h, first.y, first.h, false) };
}
/** The least move of the view that brings `b` whole into `room`; what is too big shows its beginning. */
export function show(v: View, b: Box, room: Box): View {
  const g = { ...toGlass(v, b), w: b.w * v.k, h: b.h * v.k }; const one = (at: number, size: number, lo: number, len: number) => (size > len ? lo + 12 - at : at < lo ? lo - at : at + size > lo + len ? lo + len - at - size : 0);
  return { ...v, x: v.x + one(g.x, g.w, room.x, room.w), y: v.y + one(g.y, g.h, room.y, room.h) };
}
/** A run is followed: the card of the step that works or waits stands in the middle of `room`, as near to it as the ends of the scheme let it: beyond them there is nothing to see. In a
 *  direction the whole scheme has room in, all of it is shown and then stands — a step on another branch moves nothing up or down, and the last one leaves no half of the canvas empty. */
export function follow(v: View, b: Box, all: Box, room: Box): View {
  const one = (o: number, lo: number, size: number, at: number, len: number, mid: number) => {
    const end = at + len - (lo + size) * v.k, start = at - lo * v.k; return size * v.k > len + 1 ? clamp(at + len / 2 - mid * v.k, end, start) : o < start - 1 ? start : o > end + 1 ? end : o;
  };
  const x = one(v.x, all.x, all.w, room.x, room.w, b.x + b.w / 2), y = one(v.y, all.y, all.h, room.y, room.h, b.y + b.h / 2); return x === v.x && y === v.y ? v : { ...v, x, y };
}
const pull = (dx: number) => Math.max(36, Math.abs(dx) / 2);
const bend = (a: Pt, b: Pt) => { const q = pull(b.x - a.x); return ` C${a.x + q},${a.y} ${b.x - q},${b.y} ${b.x},${b.y}`; };
/** A line from the right end `a` to the left end `b`, level at both; `lanes` — where it passes columns (arrange.ts), each `wide` long. */
export function line(a: Pt, lanes: readonly Pt[], b: Pt, wide: number): string { let d = `M${a.x},${a.y}`, p = a; for (const l of lanes) { d += `${bend(p, l)} H${l.x + wide}`; p = { x: l.x + wide, y: l.y }; } return d + bend(p, b); }
/** Where "+" stands: on the middle lane, else on the curve — in its middle, behind the word "yes" or "no" at 0.62 of it. */
export function plusAt(a: Pt, lanes: readonly Pt[], b: Pt, wide: number, worded: boolean): Pt {
  if (lanes.length) { const l = lanes[lanes.length >> 1]; return { x: l.x + wide / 2, y: l.y }; }
  const t = worded ? 0.62 : 0.5, u = 1 - t, q = pull(b.x - a.x); const c = [u * u * u, 3 * u * u * t, 3 * u * t * t, t * t * t];
  return { x: c[0] * a.x + c[1] * (a.x + q) + c[2] * (b.x - q) + c[3] * b.x, y: (c[0] + c[1]) * a.y + (c[2] + c[3]) * b.y };
}
/** An arrow back: out of the right end `a`, down to the height `y` — below the cards it goes round —, along there to the left, and up into the left end `b` from below. `mid` — the middle of the long part: its pill stands there. */
export function ring(a: Pt, b: Pt, y: number): { d: string; mid: Pt } {
  const r = 26, x1 = a.x + r, x0 = b.x - r, side = Math.max(r * 2, Math.min(90, (y - a.y) / 2)), left = Math.max(r * 2, Math.min(90, (y - b.y) / 2));
  // (two steps side by side, or one under the other where the owner has put them so: the long part has at least the width of its pill)
  const from = Math.max(x1, x0 + 40); return { d: `M${a.x},${a.y} C${a.x + r * 1.6},${a.y} ${from + r},${y - side * 0.35} ${from - r * 0.6},${y} H${x0 + r * 0.6} C${x0 - r},${y - left * 0.35} ${b.x - r * 1.6},${b.y} ${b.x},${b.y}`, mid: { x: (from + x0) / 2, y } };
}
/** How far the pills of the arrows back move aside so that none lies on another: their words keep their size while the scheme is shown small, and two circles run closer to one another then than a pill is high. The upper one stays; the lower one goes along its own line to the nearest place that is free, to the left first. `w`, `h` — a pill's size, as the scheme is measured. */
export function apart(pills: readonly { key: string; at: Pt; w: number }[], h: number): Map<string, number> {
  const done: { x: number; y: number; w: number }[] = [], by = new Map<string, number>();
  for (const { key, at, w } of [...pills].sort((a, b) => a.at.y - b.at.y)) {
    const near = done.filter((o) => Math.abs(o.y - at.y) < h), far = (o: { w: number }) => (o.w + w) / 2, free = (x: number) => near.every((o) => Math.abs(o.x - x) >= far(o) - 0.01);
    const x = [at.x, ...near.flatMap((o) => [o.x - far(o), o.x + far(o)])].filter(free).sort((p, q) => Math.round(Math.abs(p - at.x)) - Math.round(Math.abs(q - at.x)) || p - q)[0] ?? at.x; done.push({ x, y: at.y, w }); by.set(key, x - at.x);
  }
  return by;
}
export interface Guide { x?: number; y?: number; from: number; to: number }
/** A dragged card near an edge or the middle of another (6 px of the glass) takes its line; else the grid of 8. */
export function snap(b: Box, others: readonly Box[], k: number): Pt & { guides: Guide[] } {
  const near = 6 / k; const guides: Guide[] = [];
  const axis = (at: number, size: number, of: (o: Box) => [number, number], side: (o: Box) => [number, number]) => {
    let best: { d: number; v: number; line: number; o: Box } | null = null;
    for (const o of others) { const [p, s] = of(o); for (const f of [0, 0.5, 1]) { const line = p + s * f, d = line - (at + size * f); if (Math.abs(d) <= near && (!best || Math.abs(d) < Math.abs(best.d) - 0.01)) best = { d, v: at + d, line, o }; } }
    return best && { ...best, side: side(best.o) };
  };
  const X = axis(b.x, b.w, (o) => [o.x, o.w], (o) => [o.y, o.h]), Y = axis(b.y, b.h, (o) => [o.y, o.h], (o) => [o.x, o.w]);
  const x = X ? X.v : Math.round(b.x / 8) * 8, y = Y ? Y.v : Math.round(b.y / 8) * 8;
  if (X) guides.push({ x: X.line, from: Math.min(y, X.side[0]), to: Math.max(y + b.h, X.side[0] + X.side[1]) });
  if (Y) guides.push({ y: Y.line, from: Math.min(x, Y.side[0]), to: Math.max(x + b.w, Y.side[0] + Y.side[1]) });
  return { x: Math.round(x), y: Math.round(y), guides };
}
/** How far the view goes in a frame (16 ms) while a card or an arrow is held at the edge: from 48 px on, 14 px at the edge itself. */
export const nudge = (p: Pt, w: number, h: number): Pt => { const one = (v: number, len: number) => (v < 48 ? Math.min(14, ((48 - v) / 48) * 14) : v > len - 48 ? -Math.min(14, ((v - len + 48) / 48) * 14) : 0); return { x: one(p.x, w), y: one(p.y, h) }; };
/** The free place nearest to the middle of what is seen, 24 px from the other cards; none — the middle. */
export function freeSpot(size: { w: number; h: number }, others: readonly Box[], seen: Box): Pt {
  const mid = { x: seen.x + (seen.w - size.w) / 2, y: seen.y + (seen.h - size.h) / 2 }; const ok = (p: Pt) => p.x >= seen.x && p.y >= seen.y && p.x + size.w <= seen.x + seen.w && p.y + size.h <= seen.y + seen.h && !others.some((o) => p.x < o.x + o.w + 24 && o.x < p.x + size.w + 24 && p.y < o.y + o.h + 24 && o.y < p.y + size.h + 24);
  let best = mid, d = Infinity; for (let i = -40; i <= 40; i++) for (let j = -40; j <= 40; j++) { const p = { x: mid.x + i * 24, y: mid.y + j * 24 }, n = i * i + j * j; if (n < d && ok(p)) { best = p; d = n; } }
  return { x: Math.round(best.x / 8) * 8, y: Math.round(best.y / 8) * 8 };
}
/** Places for the steps that have none where the owner has fixed the others: between the two neighbours, right of the one before, left of the one behind, else on
 *  a free place of what is `seen`; then down until no card is near. `move` — an act on the canvas: the cards behind go right to make room between two. */
export function spots(g: Graph, height: (id: string) => number, seen: Box, move: boolean): Record<string, [number, number]> {
  const at = new Map<string, Pt>(g.steps.flatMap((s) => (typeof s.x === 'number' && typeof s.y === 'number' ? [[s.id, { x: s.x, y: s.y }] as const] : []))); const out: Record<string, [number, number]> = {};
  const col = columns(g), mid = (id: string) => at.get(id)!.y + height(id) / 2, STEP = CARD_W + GAP_X;
  for (const { id } of g.steps.filter((s) => !at.has(s.id)).sort((a, b) => col.get(a.id)! - col.get(b.id)!)) {
    const h = height(id), near = (ids: string[], far: 1 | -1) => ids.filter((x) => at.has(x)).sort((a, b) => far * (at.get(b)!.x - at.get(a)!.x))[0];
    const l = forth(g).arrows, a = near(l.filter((w) => w.to === id).map((w) => w.from), 1), b = near(l.filter((w) => w.from === id).map((w) => w.to), -1); let p: Pt;
    if (a && b) {
      const gap = at.get(b)!.x - at.get(a)!.x - CARD_W, miss = CARD_W + 2 * GAP_X - gap, from = at.get(b)!.x;
      if (move && miss > 0) for (const [k, q] of at) if (q.x >= from && k !== a) { at.set(k, { x: q.x + miss, y: q.y }); out[k] = [q.x + miss, q.y]; }
      p = { x: (at.get(a)!.x + at.get(b)!.x) / 2, y: (mid(a) + mid(b)) / 2 - h / 2 };
    } else p = a ? { x: at.get(a)!.x + STEP, y: mid(a) - h / 2 } : b ? { x: at.get(b)!.x - STEP, y: mid(b) - h / 2 } : freeSpot({ w: CARD_W, h }, [...at].map(([k, q]) => ({ ...q, w: CARD_W, h: height(k) })), seen);
    p = { x: Math.round(p.x), y: Math.round(p.y) };
    while ([...at].some(([k, q]) => Math.abs(q.x - p.x) < CARD_W + 24 && p.y - LINE_H - GAP_Y < q.y + height(k) && q.y - LINE_H - GAP_Y < p.y + h)) p.y += 8;
    at.set(id, p); out[id] = [p.x, p.y];
  }
  return out;
}
/** What a press at `p` of the glass means where the places to press lie over each other: the nearest one within its `r`. */
export const nearest = <T extends Pt & { r: number }>(p: Pt, marks: readonly T[]): T | null => marks.map((m) => ({ m, d: Math.hypot(m.x - p.x, m.y - p.y) })).filter((x) => x.d <= x.m.r).sort((a, b) => a.d - b.d)[0]?.m ?? null;
