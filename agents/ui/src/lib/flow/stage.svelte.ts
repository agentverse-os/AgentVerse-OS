// The canvas in motion: what is measured of the cards, where they stand now and where they go, the view and its flights. No pointer and no markup —
// FlowCanvas.svelte has both. The numbers are glass.ts and arrange.ts; one loop of frames moves the cards, the lines and the view together, from where they are.
import { arrange, CARD_W, LINE_H, RING_GAP, ringLevels } from './arrange';
import { around, fit, follow, K_MIN, show, spots, toGlass, toWorld, zoomAt, type Box, type Pt, type View } from './glass';
import { keyOf, stepOf, type Arrow, type Exit, type Graph } from './graph';
import type { OpenFlow } from './open.svelte';

/** Of a card as it is drawn: its height, and the middles of its rows "yes" and "no". `full` — with the text that is being written in it: it grows with that one,
 *  and its ends and the cards around it stay where they are by `h` until the field is left. */
export interface Size { h: number; yes: number; no: number; full: number }
type Places = ReadonlyMap<string, Pt>;
type Lanes = ReadonlyMap<string, readonly Pt[]>;

/** The height of a new card before it is measured. */
export const HEIGHT: Record<string, number> = { start: 84, agent: 176, bot: 176, condition: 180, ask: 106, send: 142 };
const ARRANGE = 320, FLY = 240, LIT = 1000, HOLD_Z = 150, FRESH = 200;
/** what the bar over the chosen card takes above it, on the glass */
const BAR = 44;
const REST: View = { x: 0, y: 0, k: 1 };
const ease = (t: number) => 1 - (1 - t) ** 3;
const mix = (a: Pt, b: Pt, p: number): Pt => (p >= 1 ? b : { x: a.x + (b.x - a.x) * p, y: a.y + (b.y - a.y) * p });
const same = (a: Pt | undefined, b: Pt | undefined) => a === b || (!!a && !!b && a.x === b.x && a.y === b.y);
const placed = (s: { x?: number; y?: number }) => typeof s.x === 'number' && typeof s.y === 'number';
/** less motion is asked for, or nobody sees the page (no frames come then): everything at once */
const calm = () => matchMedia('(prefers-reduced-motion: reduce)').matches || document.hidden;
/** how large the canvas was when a workflow was left: its view is kept for that size */
const left = new WeakMap<OpenFlow, { w: number; h: number }>();
/** the workflows whose view the owner has moved or zoomed himself: it is his from then on */
const his = new WeakSet<OpenFlow>();

export class Stage {
  /** the canvas on the glass */
  w = $state(0); h = $state(0);
  sizes = $state.raw<ReadonlyMap<string, Size>>(new Map());
  /** where the cards are drawn now, and the ways of the lines that pass columns */
  places = $state.raw<Places>(new Map());
  lanes = $state.raw<Lanes>(new Map());
  /** everything is measured and has its place: before that nothing is shown */
  ready = $state(false);
  /** one more when a height has changed enough for the cards to arrange themselves anew */
  grown = $state(0);
  /** the card whose frame lights up */
  lit = $state('');
  /** cards that have just come: they fade in at their place */
  fresh = $state.raw<ReadonlySet<string>>(new Set());
  /** the zoom the areas to press are counted by: written when the zoom has come to rest — at every step of a pinch it would lay all cards out again */
  z = $state(1);
  /** the cards stand by themselves (not where the owner has put them) */
  auto = true;
  /** called in every frame while a card or an arrow is held (the canvas goes on at its edge); false — no more */
  hand: ((ms: number) => boolean) | null = null;

  #f: OpenFlow; #graph: () => Graph | null; #coarse: () => boolean;
  #nodes = new Map<string, HTMLElement>(); #ro: ResizeObserver; #laid = new Map<string, number>();
  #move: { from: Places; to: Places; lanes: { key: string; from: readonly Pt[]; to: readonly Pt[] }[]; end: Lanes; t0: number; shift: Pt; done: number } | null = null;
  #flight: { from: View; to: View; t0: number; ms: number } | null = null;
  #top = 0; #raf = 0; #last = 0; #litT: ReturnType<typeof setTimeout> | undefined; #zT: ReturnType<typeof setTimeout> | undefined; #freshT: ReturnType<typeof setTimeout> | undefined;

  constructor(f: OpenFlow, graph: () => Graph | null, coarse: () => boolean) {
    this.#f = f; this.#graph = graph; this.#coarse = coarse; if (f.view) this.z = f.view.k;
    this.#ro = new ResizeObserver((l) => this.#measure(l.map((e) => (e.target as HTMLElement).dataset.step!)));
  }
  destroy() { cancelAnimationFrame(this.#raf); clearTimeout(this.#litT); clearTimeout(this.#zT); clearTimeout(this.#freshT); this.#ro.disconnect(); if (this.w) left.set(this.#f, { w: this.w, h: this.h }); }

  // ---------- the cards
  /** `use:stage.card`: its box is measured, and measured again when it changes. The zoom changes neither number. */
  card = (el: HTMLElement) => {
    const id = el.dataset.step!; this.#nodes.set(id, el); this.#ro.observe(el);
    return { destroy: () => { this.#ro.unobserve(el); if (this.#nodes.get(id) === el) this.#nodes.delete(id); } };
  };
  node = (id: string) => this.#nodes.get(id) ?? null;
  #still = '';
  /** a text of this card is open; '' — none is: the one that was shut is measured as it stands now */
  still(id: string) { const was = this.#still; if (was === id) return; this.#still = id; if (was) this.#measure([was]); }
  height = (id: string): number => { const s = this.sizes.get(id); if (s) return s.h; const g = this.#graph(); return HEIGHT[(g && stepOf(g, id)?.kind) ?? ''] ?? HEIGHT.start; };
  #measure(ids: Iterable<string>) {
    let next: Map<string, Size> | null = null, grown = false;
    for (const id of ids) {
      const el = this.#nodes.get(id); if (!el || !el.offsetHeight) continue; const h = el.offsetHeight, was = this.sizes.get(id);
      const row = (x: string) => { const r = el.querySelector<HTMLElement>(`[data-exit="${x}"]`); return r ? r.offsetTop + r.offsetHeight / 2 : h / 2; };
      const now: Size = { h: id === this.#still && was ? was.h : h, yes: row('yes'), no: row('no'), full: h }; if (was && was.h === now.h && was.full === h && was.yes === now.yes && was.no === now.no) continue;
      (next ??= new Map(this.sizes)).set(id, now); const laid = this.#laid.get(id); if (laid !== undefined && Math.abs(laid - now.h) >= 8) grown = true;
    }
    if (next) this.sizes = next; if (grown) this.grown++;
  }
  /** The end of a card an arrow begins or ends at. */
  end(id: string, side: 'in' | Exit, at: Places = this.places): Pt | null {
    const p = at.get(id); if (!p) return null; const s = this.sizes.get(id), h = this.height(id);
    return side === 'in' ? { x: p.x, y: p.y + h / 2 } : { x: p.x + CARD_W, y: p.y + (side && s ? s[side] : h / 2) };
  }
  /** Where they will stand when the present motion is over. */
  get goals(): Places { return this.#move?.to ?? this.places; }
  /** A card with the line above it, in the world. */
  box(id: string, at: Places = this.goals): Box | null { const p = at.get(id); return p ? { x: p.x, y: p.y - LINE_H, w: CARD_W, h: (this.sizes.get(id)?.full ?? this.height(id)) + LINE_H } : null; }
  /** The boxes of all, without the lines above: what a pulled card snaps to. */
  others(id: string): Box[] { return [...this.places].filter(([k]) => k !== id).map(([k, p]) => ({ ...p, w: CARD_W, h: this.height(k) })); }

  /** A step that is shown without a place of its own keeps the one it is shown at. */
  #shown(g: Graph): Graph { return { ...g, steps: g.steps.map((s) => { const p = placed(s) ? null : this.goals.get(s.id); return p ? { ...s, x: Math.round(p.x), y: Math.round(p.y) } : s; }) }; }
  #where(g: Graph): { at: Map<string, Pt>; lanes: Map<string, Pt[]> } {
    if (!g.placed) return arrange(g, this.height);
    const all = this.auto ? g : this.#shown(g), at = new Map(all.steps.filter(placed).map((s) => [s.id, { x: s.x!, y: s.y! }]));
    if (at.size < all.steps.length) for (const [id, [x, y]] of Object.entries(spots(all, this.height, this.seen, false))) at.set(id, { x, y });
    return { at, lanes: new Map() };
  }
  /** `OpenFlow.spots`: the places an act made here gives to the steps that have none; a new one between two makes room for itself. */
  spots = (g: Graph): Record<string, [number, number]> => {
    const all = this.#shown(g), out = spots(all, this.height, this.seen, true);
    for (const s of all.steps) if (!out[s.id] && placed(s) && !placed(stepOf(g, s.id)!)) out[s.id] = [s.x!, s.y!]; return out;
  };

  /** The cards go where they belong by the present scheme; the first time without motion, and the first view with it. */
  layout() {
    const g = this.#graph(); if (!g || !this.w) return; this.#measure(g.steps.map((s) => s.id).filter((id) => !this.sizes.has(id)));
    const to = this.#where(g), was = this.auto; this.#laid = new Map(g.steps.map((s) => [s.id, this.height(s.id)])); this.auto = !g.placed;
    if (!this.ready) { this.places = to.at; this.lanes = to.lanes; this.ready = true; if (!this.#f.view) this.first(); return; }
    const goals = this.goals, ends = this.#move?.end ?? this.lanes, still = goals.size === to.at.size && [...to.at].every(([id, p]) => same(goals.get(id), p));
    if (still && ends.size === to.lanes.size && [...to.lanes].every(([k, l]) => { const e = ends.get(k); return e?.length === l.length && l.every((p, i) => same(e[i], p)); })) return;
    const come = [...to.at.keys()].filter((id) => !this.places.has(id)); if (come.length) { this.fresh = new Set(come); clearTimeout(this.#freshT); this.#freshT = setTimeout(() => { this.fresh = new Set(); }, FRESH); }
    // the chosen card keeps its place on the glass while the cards arrange themselves: the view goes with it
    const from = this.places, sel = this.#f.sel, a = sel && was && this.auto ? from.get(sel) : null, b = sel ? to.at.get(sel) : null, shift = a && b ? { x: b.x - a.x, y: b.y - a.y } : { x: 0, y: 0 };
    if (calm()) { this.#move = null; this.places = to.at; this.lanes = to.lanes; this.#pan(-shift.x, -shift.y); return; }
    // a new card stands at its place at once
    const start = new Map([...to.at].map(([id, p]) => [id, from.get(id) ?? p]));
    this.#move = { from: start, to: to.at, lanes: this.#ways(g, start, to), end: to.lanes, t0: 0, shift, done: 0 }; this.#step(0); this.#wake();
  }
  /** A line that gets lanes, or loses them, begins and ends on the straight way between its ends. */
  #ways(g: Graph, from: Places, to: { at: Places; lanes: Lanes }) {
    const on = (a: Arrow, at: Places, l: readonly Pt[]): Pt[] => { const p = this.end(a.from, a.exit, at)!, q = this.end(a.to, 'in', at)!; return l.map((_, i) => mix({ x: p.x, y: p.y }, { x: q.x - CARD_W, y: q.y }, (i + 1) / (l.length + 1))); };
    return g.arrows.flatMap((a) => {
      const key = keyOf(a), now = this.lanes.get(key), then = to.lanes.get(key), l = then ?? now; if (!l || !from.has(a.from) || !from.has(a.to)) return [];
      return [{ key, from: now && now.length === l.length ? now : on(a, from, l), to: then ?? on(a, to.at, l) }];
    });
  }
  #step(p: number) {
    const m = this.#move!, e = ease(p); this.places = p >= 1 ? m.to : new Map([...m.to].map(([id, q]) => [id, mix(m.from.get(id)!, q, e)]));
    this.lanes = p >= 1 ? m.end : new Map(m.lanes.map((l) => [l.key, l.to.map((q, i) => mix(l.from[i], q, e))]));
    this.#pan(-m.shift.x * (e - m.done), -m.shift.y * (e - m.done)); m.done = e; if (p >= 1) this.#move = null;
  }
  /** A card is taken in the hand, or pushed by a key: what is on its way arrives at once, and nothing goes by itself after it. */
  put(at: Places, lanes: Lanes = this.lanes) { if (this.#move) this.#step(1); this.places = at; this.lanes = lanes; }
  settle() { if (this.#move) this.#step(1); }

  // ---------- the view
  get view(): View { return this.#f.view ?? REST; }
  set view(v: View) { const k = this.#f.view?.k; this.#f.view = v; if (v.k !== k) { clearTimeout(this.#zT); this.#zT = setTimeout(() => { this.z = this.view.k; }, HOLD_Z); } }
  /** where it will be when the present flight is over */
  get goal(): View { return this.#flight?.to ?? this.view; }
  /** The canvas free of the bars. */
  get room(): Box { return { x: 16, y: 16, w: Math.max(1, this.w - 32), h: Math.max(1, this.h - 80) }; }
  get floor(): number { return this.#coarse() ? 0.7 : 0.75; }
  /** What is seen of the world. */
  get seen(): Box { const r = this.room, v = this.goal; return { ...toWorld(v, r), w: r.w / v.k, h: r.h / v.k }; }
  all(): Box | null {
    const l = [...this.goals.keys()].map((id) => this.box(id)!); if (!l.length) return null; const all = around(l), g = this.#graph(), low = g ? Math.max(-Infinity, ...ringLevels(g, this.goals, this.height).values()) : -Infinity;
    // (an arrow back runs below the cards, with its pill)
    return low + RING_GAP / 2 > all.y + all.h ? { ...all, h: low + RING_GAP / 2 - all.y } : all;
  }
  /** Both change together: the world moved by `x`, `y`, a flight on its way goes to where it would have gone. */
  #pan(x: number, y: number) { if (!x && !y) return; const by = (v: View) => ({ ...v, x: v.x + x * v.k, y: v.y + y * v.k }); this.view = by(this.view); if (this.#flight) this.#flight = { ...this.#flight, from: by(this.#flight.from), to: by(this.#flight.to) }; }
  /** The hand takes the view over. */
  halt() { this.#flight = null; }
  /** …and has moved it */
  moved() { his.add(this.#f); }
  fly(to: View, ms = FLY) {
    // (a flight is to a place of the cards as they will stand: the view does not go with the chosen one as well)
    if (this.#move) { this.#move.shift = { x: 0, y: 0 }; }
    const v = this.view; if (to.x === v.x && to.y === v.y && to.k === v.k) { this.#flight = null; return; }
    if (calm() || !ms) { this.#flight = null; this.view = to; return; } this.#flight = { from: v, to, t0: 0, ms }; this.#wake();
  }
  /** The first view: all of it, not nearer than 100 % and not farther than can be read; does it not fit — its beginning, or the step the run stands at in the middle. */
  first() {
    const g = this.#graph(), all = this.all(); if (!g || !all) return; const r = this.#f.run, on = r?.step ? this.box(r.step.id) : null, start = g.steps.find((s) => s.kind === 'start');
    this.#flight = null; this.view = fit(all, this.room, this.floor, on ?? (start && this.box(start.id)) ?? all, !!on); this.z = this.view.k;
    const sel = this.#f.sel && this.box(this.#f.sel); if (sel) this.view = show(this.view, sel, this.room);
  }
  /** A step was put in or taken out, and the owner has not moved the canvas: the first view of the scheme as it is now, with that step in sight — a card more does not push the last one out of the window.
   *  false — the view is his. */
  refit(id: string): boolean {
    const g = this.#graph(), all = this.all(); if (his.has(this.#f) || !g || !all) return false; const start = g.steps.find((s) => s.kind === 'start'), v = fit(all, this.room, this.floor, (start && this.box(start.id)) ?? all), b = id ? this.box(id) : null;
    this.fly(b ? show(v, b, this.room) : v); return true;
  }
  /** "Show all": the view is the canvas's own again. */
  fit() { const g = this.#graph(), all = this.all(); if (!g || !all) return; his.delete(this.#f); const start = g.steps.find((s) => s.kind === 'start'); this.fly(fit(all, this.room, K_MIN, (start && this.box(start.id)) ?? all)); }
  /** Nearer or farther around a point of the glass, the middle of what is free by itself. */
  zoom(k: number, p: Pt = { x: this.room.x + this.room.w / 2, y: this.room.y + this.room.h / 2 }, ms = 0) { this.fly(zoomAt(this.goal, p, k), ms); }
  whole(id: string): boolean { const b = this.box(id), v = this.goal; return !!b && same(show(v, b, this.room), v); }
  /** The least way that brings a card into sight, near enough to be read; one that is seen already lights up. `bar` — with room for its bar above it, where there is that much. */
  show(id: string, light = true, bar = false) {
    const b = this.box(id); if (!b) return; const v = this.goal, near = v.k < this.floor ? zoomAt(v, toGlass(v, { x: b.x + b.w / 2, y: b.y + b.h / 2 }), this.floor) : v, r = this.room, up = bar && b.h * near.k + BAR <= r.h ? BAR : 0, to = show(near, b, { ...r, y: r.y + up, h: r.h - up });
    if (to.x === v.x && to.y === v.y && to.k === v.k) { if (light) this.light(id); } else this.fly(to);
  }
  /** The step a run stands at, in the middle or as near to it as the scheme goes; while the whole scheme is in sight nothing moves. */
  stand(id: string) { const b = this.box(id), all = this.all(); if (b && all) this.fly(follow(this.goal, b, all, this.room)); }
  light(id: string) { this.lit = ''; clearTimeout(this.#litT); requestAnimationFrame(() => { this.lit = id; }); this.#litT = setTimeout(() => { this.lit = ''; }, LIT); }

  /** The canvas has another size: what stood in its middle stays in the middle; a line that comes in over it (`top` — where the canvas begins on the glass) moves nothing.
   *  `on` — the step of a run that is followed: it goes to the new middle; `keep` — the chosen card stays in sight. One of no size (the keyboard of a Fold) changes nothing. */
  resize(w: number, h: number, on = '', keep = '', top = 0) {
    if (!w || !h || (w === this.w && h === this.h)) return; const first = !this.w, was = first ? left.get(this.#f) : { w: this.w, h: this.h }, down = first ? 0 : top - this.#top, seen = !first && !!keep && this.#touches(keep); this.w = w; this.h = h; this.#top = top;
    if (was) { const by = (v: View) => ({ ...v, x: v.x + (w - was.w) / 2, y: v.y - down + (h + down - was.h) / 2 }); if (this.#f.view) this.view = by(this.view); if (this.#flight) this.#flight = { ...this.#flight, from: by(this.#flight.from), to: by(this.#flight.to) }; }
    if (first) return this.layout(); if (on) this.stand(on); else if (seen) this.show(keep, false, !this.#coarse());
  }
  /** some of it is in the room */
  #touches(id: string) { const b = this.box(id), s = this.seen; return !!b && b.x < s.x + s.w && s.x < b.x + b.w && b.y < s.y + s.h && s.y < b.y + b.h; }

  // ---------- the frames
  #wake() { if (!this.#raf) { this.#last = 0; this.#raf = requestAnimationFrame(this.#frame); } }
  /** The hand holds something: frames come while `hand` says so. */
  hold(f: (ms: number) => boolean) { this.hand = f; this.#wake(); }
  #frame = (now: number) => {
    this.#raf = 0; const ms = this.#last ? Math.min(50, now - this.#last) : 16; this.#last = now;
    // (a motion begins with its first frame: what came before it — a slow layout — is not cut out of it)
    const m = this.#move; if (m) { m.t0 ||= now; this.#step(Math.min(1, (now - m.t0) / ARRANGE)); }
    const v = this.#flight; if (v) { v.t0 ||= now; const p = Math.min(1, (now - v.t0) / v.ms), e = ease(p); if (p >= 1) { this.#flight = null; this.view = v.to; } else this.view = { ...mix(v.from, v.to, e), k: v.from.k + (v.to.k - v.from.k) * e }; }
    if (this.hand && !this.hand(ms)) this.hand = null;
    if ((this.#move || this.#flight || this.hand) && !this.#raf) this.#raf = requestAnimationFrame(this.#frame);
  };
}
