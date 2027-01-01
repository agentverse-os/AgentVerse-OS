<!-- The canvas of a workflow: the world with its cards and lines, the hand that moves them — mouse, wheel, trackpad, finger, keys —, the arrow being drawn, the
     menus of the canvas, the bars. Where the cards stand and how the view flies is stage.svelte.ts's, the look of a card FlowCard.svelte's. A press is not a drag
     until it has moved (4 px, 8 under a finger): only then the pointer is taken by the canvas, so the rows and the buttons of a card keep their presses. -->
<script lang="ts">
  import { onMount, tick, untrack } from 'svelte';
  import Icon from '../Icon.svelte';
  import { t } from '../i18n';
  import { menu, type MenuItem } from '../menu.svelte';
  import { toast } from '../toast.svelte';
  import { stepName } from '../flowsLite';
  import { CARD_W, columns, LINE_H, parts, RING_GAP, ringLevels } from './arrange';
  import { apart, line, nearest, nextStep, nudge, plusAt, ring, snap, toGlass, toWorld, zoomAt, type Box, type Guide, type Pt, type View } from './glass';
  import { atEnd, behind, exitsOf, goesBack, into, isBack, keyOf, out, stepOf, type Arrow, type Exit, type Graph, type Step, type Why } from './graph';
  import type { AddAt, OpenFlow } from './open.svelte';
  import { backTo, cardWords, iconOf, REST, ringTone, ringWords, walked, type Look } from './say';
  import FlowCard from './FlowCard.svelte';
  import { letterAt } from './TextField.svelte';
  import { afterItems, connectItems } from './parts.svelte';
  import { HEIGHT, Stage } from './stage.svelte';

  // `onadd` — a kind is asked for at a place, `el` — where its menu stands; `adding` — the chooser of a finger is open for it. `onopen` — what a step did, or its
  // settings under a finger; `onrest` — the empty canvas was pressed; `onleave` — Escape with nothing left to leave here. `ontell` — for a reader: what was
  // connected, deleted, brought back. `told` — the step that is told of beside the canvas though no card is chosen: its card is marked where its state does not mark
  // it. `onring` — an arrow back was pressed: its two fields are asked for.
  let { f, coarse, onadd, onopen, adding = false, told = '', onrest, onleave, onchat, onstart, ontell, onring }: {
    f: OpenFlow; coarse: boolean; onadd: (at: AddAt, el: HTMLElement) => void; onopen: (id: string) => void; adding?: boolean; told?: string;
    onrest?: () => void; onleave?: () => void; onchat?: (chat: string) => void; onstart?: () => void; ontell?: (words: string) => void; onring?: (key: string) => void;
  } = $props();

  // ---------- what is drawn
  let root = $state<HTMLElement>(null!), pin = $state<HTMLElement>(null!);
  let last: Graph | null = null;
  /** The scheme: while another run is being read the one that was there stays. A run that was skipped has none: the present one, only to be looked at. */
  const g = $derived.by((): Graph | null => { const now = f.drawn ?? (f.run?.state === 'skipped' ? f.graph : null); if (now) last = now; return now ?? last; });
  const steps = $derived(g?.steps ?? []), locked = $derived(f.locked !== '');
  const looks = $derived(new Map(steps.map((s) => [s.id, f.look(s.id)])));
  const stage = untrack(() => new Stage(f, () => g, () => coarse));

  /** the part of a card that is open: its name, a text, the schedule */
  let open = $state.raw<{ id: string; key: string; caret: number | null } | null>(null);
  /** a card in the hand; the hairlines it snaps to */
  let drag = $state.raw<(Pt & { id: string }) | null>(null), guides = $state.raw<Guide[]>([]);
  /** the chosen card under a finger that has held it: it has risen, and goes with the finger from now on */
  let lifted = $state('');
  /** An arrow being drawn, or an end that waits for the second one (`to` is null). `may` — of every card, why it cannot take it. `held` — let go on the empty canvas: the line stays
   *  while a kind is being chosen. */
  interface Draw { id: string; side: 'in' | 'out'; exit: Exit; may: Map<string, Why | null>; to: Pt | null; over: string; end: Exit; why: Why | null; held: boolean }
  let draw = $state.raw<Draw | null>(null);
  /** the chosen arrow; the arrow the pointer is at, with the place of its cross */
  let arrow = $state(''), hover = $state.raw<{ key: string; at: Pt; side: number } | null>(null);
  /** why an arrow or a step cannot be, said at the place it was tried */
  let why = $state.raw<{ words: string; at: Pt; /** it may be, and this is what it will do */ fine?: boolean } | null>(null);
  let holding = $state(false), panning = $state(false), awake = $state(document.hasFocus());
  const where = $derived.by(() => { const d = drag, at = stage.places; return d ? new Map(at).set(d.id, d) : at; });

  /** `back` — it leads back, below the cards of its circle; `plus` is where its pill stands then */
  interface Wire { key: string; a: Arrow; d: string; from: Pt; to: Pt; plus: Pt; back: boolean }
  const wires = $derived.by((): Wire[] => { const at = where, lanes = stage.lanes, levels = g ? ringLevels(g, at, stage.height) : new Map<string, number>(); return (g?.arrows ?? []).flatMap((a): Wire[] => {
    if (isBack(a)) { const key = keyOf(a), from = stage.end(a.from, a.exit, at), to = stage.end(a.to, 'in', at), y = levels.get(key); if (!from || !to || y === undefined) return []; const r = ring(from, to, y); return [{ key, a, from, to, d: r.d, plus: r.mid, back: true }]; }
    const key = keyOf(a), from = stage.end(a.from, a.exit, at), to = stage.end(a.to, 'in', at), l = lanes.get(key) ?? []; return from && to ? [{ key, a, from, to, d: line(from, l, to, CARD_W), plus: plusAt(from, l, to, CARD_W, a.exit !== ''), back: false }] : [];
  }); });
  /** Bright towards the step the run stands at — marching while it works, still while it waits for the owner or for its next try —, solid where it has gone. */
  const WENT: Partial<Record<Look['tone'], string>> = { work: 'work', wait: 'wait', pause: 'wait', done: 'done' };
  /** (an arrow back: where its circle stands) */
  const wentBack = (a: Arrow): string | undefined => { const c = f.ring(a), to = looks.get(a.to)?.tone; return !c || (c.round < 2 && !c.waits) ? undefined : c.waits ? 'wait' : to === 'work' || to === 'wait' || to === 'pause' ? WENT[to] : 'done'; };
  const went = $derived(new Map((g?.arrows ?? []).map((a) => { if (isBack(a)) return [keyOf(a), wentBack(a)]; const p = looks.get(a.from) ?? REST, q = looks.get(a.to) ?? REST; return [keyOf(a), walked(p, q, a.exit) ? 'done' : p.tone === 'done' && p.exit === a.exit ? WENT[q.tone] : undefined]; })));
  const near = $derived(stage.view.k >= (coarse ? 0.6 : 0.4));
  /** "+" on the arrows: not while a run is shown — the lines have something else to say then —, and not where it could not be hit */
  const pluses = $derived(!locked && !f.run && near);
  /** From so far no field of a card can be read: it shows what it is, its name and its mark, as large as a letter has to be. */
  const far_ = $derived(stage.z < 0.5);
  /** How far the pill of an arrow back stands aside from the middle of its line then: its words have the size of a letter that can be read, too, and two circles are closer than that */
  const aside = $derived(far_ && g ? apart(wires.filter((w) => w.back).map((w) => ({ key: w.key, at: w.plus, w: (ringWords(f, w.a).length * 6.6 + 34) / stage.z })), 21 / stage.z) : null);
  const pillAt = (w: Wire): Pt => ({ x: w.plus.x + (aside?.get(w.key) ?? 0), y: w.plus.y });
  /** from left to right, then down: the way of Tab; a part that is not connected comes after */
  const order = $derived.by(() => { const s = g, at = stage.places; if (!s) return []; const col = columns(s), of = new Map(parts(s).flatMap((l, i) => l.map((id) => [id, i]))); return s.steps.map((x) => x.id).sort((a, b) => of.get(a)! - of.get(b)! || col.get(a)! - col.get(b)! || (at.get(a)?.y ?? 0) - (at.get(b)?.y ?? 0)); });
  const seat = $derived(f.sel && order.includes(f.sel) ? f.sel : order[0] ?? '');
  const nameOf = (id: string) => { const s = g && stepOf(g, id); return s ? stepName(s) : ''; };
  const wire = (key: string) => wires.find((w) => w.key === key) ?? null;

  // ---------- where the cards stand: they arrange themselves anew when the scheme or a height has changed — not under the hand and not while a field is open
  const shape = $derived(g ? JSON.stringify([g.placed, g.steps.map((s) => [s.id, s.kind, ...(g.placed ? [s.x, s.y] : [])]), g.arrows.map(keyOf)]) : '');
  $effect(() => { void shape; void stage.grown; const wait = open !== null || holding || draw !== null; if (!wait) untrack(() => stage.layout()); });
  // the text that is written makes its card higher: its ends and its neighbours wait, and what the growing card hides under the bars comes into sight
  const writes = $derived(open && open.key !== 'name' && open.key !== 'when' ? open.id : '');
  $effect(() => { const id = writes; untrack(() => stage.still(id)); });
  $effect(() => { const id = writes, full = id ? stage.sizes.get(id)?.full : 0; untrack(() => { if (full && !holding) stage.show(id, false); }); });
  /** the step a run that is followed stands at */
  const stands = $derived(f.follow && f.run?.open && !f.past ? f.run.step?.id ?? '' : ''); let stood = '';
  // (`size` first: an answer in the panel shuts it at the same moment, and the canvas is told of its own width a frame later — the view would set out for the middle of the narrow one)
  $effect(() => { const id = stands, ready = stage.ready; untrack(() => { if (ready) { if (id && id !== stood) { size(); stage.stand(id); } stood = id; } }); });
  // a past run opens where it stopped; whatever is opened — it, or the scheme again — something of it is seen
  const opened = $derived(f.past && f.runGraph ? f.run?.n ?? 0 : 0); let was = untrack(() => opened);
  $effect(() => { const n = opened; untrack(() => { if (n !== was && stage.ready) void tick().then(() => { const id = n ? f.sel ?? f.teller : ''; if (id && stage.box(id)) stage.show(id, false); else if (![...stage.goals.keys()].some((x) => stage.whole(x))) stage.fit(); }); was = n; }); });
  // another device has taken away what is in the hand, under the caret, chosen
  $effect(() => { const s = g; untrack(() => { if (!s) return; const u = hand?.what === 'press' ? hand.u : null; if (u?.id && !(u.on === 'card' || u.on === 'end' ? stepOf(s, u.id) : s.arrows.some((a) => keyOf(a) === u.id))) hand = null; if (drag && !stepOf(s, drag.id)) cancel(); if (draw && !stepOf(s, draw.id)) cancel(); if (open && !stepOf(s, open.id)) open = null; if (arrow && !s.arrows.some((a) => keyOf(a) === arrow)) arrow = ''; if (hover && !s.arrows.some((a) => keyOf(a) === hover!.key)) hover = null; }); });
  $effect(() => { const lock = locked; untrack(() => { if (lock) { open = null; cancel(); arrow = ''; hover = null; } }); });
  // (a card that had the focus is gone — undone, deleted elsewhere —: the keys go on working)
  let inside = false;
  $effect.pre(() => { void g; inside = untrack(() => !!root && root.contains(document.activeElement)); });
  $effect(() => { void g; untrack(() => { if (inside && document.activeElement === document.body) focusCard(f.sel ?? ''); }); });
  // a line let go on the empty canvas stays until a kind is chosen or the menu is shut
  $effect(() => { const on = menu.open || adding; untrack(() => { if (draw?.held && !on) draw = null; }); });

  function size() {
    const was = stage.view, h = hand; stage.resize(root.clientWidth, root.clientHeight, stands, f.sel ?? f.teller, root.getBoundingClientRect().top);
    // (a part has opened by itself while the canvas is in the hand: it goes on from where it is now)
    const v = stage.view; if (h && (h.what === 'pan' || h.what === 'pinch')) h.v0 = { ...h.v0, x: h.v0.x + v.x - was.x, y: h.v0.y + v.y - was.y };
  }
  onMount(() => {
    const kept = !!f.view; size(); if (!kept) stood = stands; const ro = new ResizeObserver(size); ro.observe(root); f.spots = stage.spots;
    // (the browser's own scrolling and zooming of a wheel, and Safari's pinch: only a listener that is not passive may take them)
    root.addEventListener('wheel', wheel, { passive: false }); let from: { v: View; p: Pt } | null = null;
    const pinch = (e: Event) => { e.preventDefault(); if (down.size) return; const x = e as Event & { scale: number; clientX: number; clientY: number }; if (e.type === 'gesturestart' || !from) { from = { v: stage.view, p: local(x) }; moved(); } else stage.view = zoomAt(from.v, from.p, from.v.k * x.scale); };
    for (const n of ['gesturestart', 'gesturechange']) root.addEventListener(n, pinch, { passive: false });
    root.addEventListener('touchend', hush, { passive: false });
    // (the schedule of "Start" is no single field that could lose the focus: a press anywhere else shuts it)
    const out = (e: PointerEvent) => { const at = e.target as Element; if (open?.key === 'when' && !root.contains(at) && !at.closest('.menu')) shut(); }; window.addEventListener('pointerdown', out, true);
    return () => { window.removeEventListener('pointerdown', out, true); clearTimeout(whyT); clearTimeout(liftT); ro.disconnect(); if (f.spots === stage.spots) f.spots = null; stage.destroy(); };
  });

  // ---------- what the board asks for
  export function fit(): void { stage.fit(); }
  /** The step comes into sight and is chosen; `part` — its field is opened too: `true` — its first text; `fresh` — it was put in just now, and not where the owner has pointed. */
  export async function flyTo(id: string, part: boolean | string = false, fresh = false): Promise<void> {
    await tick(); const s = g && stepOf(g, id); if (!s) return; if (!locked || f.sel !== id) choose(id); stage.layout(); if (!fresh || !stage.refit(id)) stage.show(id);
    if (!part || coarse || locked) return; const key = part === true ? stage.node(id)?.querySelector<HTMLElement>('[data-text]')?.dataset.part : part; if (key) show(id, key); else focusCard(id);
  }
  /** The step the place names comes into sight: it is not the owner's hand, a run that is followed goes on being followed. `light` — one that is seen already lights up. */
  export async function see(id: string, light = true): Promise<void> { await tick(); stage.layout(); stage.show(id, light); }
  /** "Arrange": at any time, and then everything is shown. */
  export function tidy(): void { shut(); cancel(); f.tidy(); stage.layout(); stage.fit(); }
  /** The pill: the view goes with the run again — of one that is over, to the step that is told of. */
  export function go(): void { const id = f.run?.step?.id ?? f.teller; f.follow = true; if (!id || !stage.box(id)) return; if (stands === id) { stood = id; stage.stand(id); } else stage.show(id, false); stage.light(id); }

  /** The focus on the card of a step: its answer has been given in the panel. */
  export function focus(id: string): void { void tick().then(() => focusCard(id)); }

  // ---------- choosing, opening
  /** the owner looks around by himself from now on: the view does not go with the run any more */
  function touched() { f.follow = false; stage.halt(); if (menu.open) menu.close(); }
  /** …and has moved or zoomed it */
  function moved() { touched(); stage.moved(); }
  function choose(id: string | null) { arrow = ''; hover = null; why = null; f.unsay(); f.sel = id; f.follow = false; }
  const focusCard = (id: string) => (stage.node(id) ?? root).focus({ preventScroll: true });
  /** A field of a card is opened: all of the card is brought into sight. */
  function show(id: string, key: string, caret: number | null = null) { f.follow = false; open = { id, key, caret }; stage.show(id, false); }
  /** (the field seals its step of undo itself when it goes; the schedule and the name have nobody else to) */
  function shut() { if (!open) return; open = null; f.seal(); }
  /** `null` — the field is left by itself (it lost the focus, Escape, its own "ready") */
  function part(id: string, key: string | null, caret: number | null = null) { if (key) show(id, key, caret); else if (open?.id === id) { const held = document.activeElement; shut(); void tick().then(() => { if (!document.activeElement || document.activeElement === document.body || document.activeElement === held) focusCard(id); }); } }
  function remove(id: string, key: boolean) {
    const s = g && stepOf(g, id); if (!s || s.kind === 'start' || locked) return; const next = out(g!, id)[0]?.to ?? into(g!, id)[0]?.from ?? '', name = stepName(s);
    f.remove(id); choose(key && next ? next : null); ontell?.(t('fl.c.deleted', { step: name })); void tick().then(() => { stage.layout(); if (key && next) { focusCard(next); if (!stage.refit(next) && !stage.whole(next)) stage.show(next, false); } else { root.focus({ preventScroll: true }); stage.refit(''); } });
  }
  function copy(id: string) { const r = f.copy(id); if ('id' in r) void flyTo(r.id, false, true).then(() => focusCard(r.id)); else refuse(f.whyWords(r.why)); }
  function cut(key: string) { const w = wire(key); if (!w || locked) return; hover = null; arrow = ''; f.cut(w.a); root.focus({ preventScroll: true }); }
  /** The two fields of an arrow back. */
  function turn_(key: string) { hover = null; arrow = ''; f.follow = false; onring?.(key); }
  /** Why not: at the place it was tried, till the next press or for four seconds. */
  let whyT: ReturnType<typeof setTimeout> | undefined;
  export function refuse(words: string, at: Pt = { x: stage.w / 2 - 134, y: stage.h - 130 }) { if (!words) return; why = { words, at }; clearTimeout(whyT); whyT = setTimeout(() => { why = null; }, 4000); ontell?.(words); }
  function join(from: string, exit: Exit, to: string, at?: Pt): boolean {
    const no = f.connect(from, exit, to); draw = null; if (no) { refuse(f.whyWords(no, from, to), at); return false; } why = null; ontell?.(t('fl.c.joined', { from: nameOf(from), to: nameOf(to) }));
    asksRound(from, exit, to); return true;
  }
  /** (a circle was drawn: how many times, and what then, is asked at once — it has its first numbers already) */
  function asksRound(from: string, exit: Exit, to: string): boolean { const on = !!f.graph?.arrows.some((a) => isBack(a) && a.from === from && a.exit === exit && a.to === to); if (on) turn_(`${from}|${exit}|${to}`); return on; }

  // ---------- an arrow
  const may = (id: string, side: 'in' | 'out', exit: Exit) => new Map(steps.map((s): [string, Why | null] => { const a = arrowTo({ id, side, exit }, s.id); return [s.id, f.refusal(a.from, a.exit, a.to)]; }));
  const begins = (id: string, side: 'in' | 'out', exit: Exit): Draw => ({ id, side, exit, may: may(id, side, exit), to: null, over: '', end: '', why: null, held: false });
  /** The arrow it would be on that card. Out of a left end it is asked the other way round: the card gives the end that is pointed at, else its first open one, else its first. */
  function arrowTo(d: Pick<Draw, 'id' | 'side' | 'exit'>, id: string, at?: Pt): Arrow {
    if (d.side === 'out') return { from: d.id, exit: d.exit, to: id }; const l = exitsOf(stepOf(g!, id)?.kind ?? ''), k = stage.view.k;
    const hit = at && l.find((x) => { const e = stage.end(id, x); return !!e && Math.hypot(e.x - at.x, e.y - at.y) * k <= 14; }); return { from: id, exit: hit ?? l.find((x) => !g!.arrows.some((a) => a.from === id && a.exit === x)) ?? l[0] ?? '', to: d.id };
  }
  /** The card under a point of the world, the line above it too; the chosen one lies on top. */
  const cardAt = (p: Pt): string => { const at = [...where.keys()], on = (id: string) => { const b = stage.box(id, where)!; return p.x >= b.x - 7 && p.x <= b.x + b.w + 7 && p.y >= b.y && p.y <= b.y + b.h; }; return f.sel && where.has(f.sel) && on(f.sel) ? f.sel : at.reverse().find(on) ?? ''; };
  function drawTo(h: Hand) {
    const d = draw; if (!d) return; const at = toWorld(stage.view, h.at), id = cardAt(at), a = id ? arrowTo(d, id, at) : null, no = a ? f.refusal(a.from, a.exit, a.to) : null, again = !!a && !no && goesBack(g!, a.from, a.to);
    draw = { ...d, to: at, over: id, end: a && d.side === 'in' ? a.exit : '', why: no }; const words = a && no ? f.whyWords(no, a.from, a.to) : again ? t('fl.ring.again') : ''; clearTimeout(whyT); why = words ? { words, at: { x: h.at.x + 14, y: h.at.y + 14 }, fine: again } : null;
  }
  /** The dashed line from its end to the pointer; over a card that can take it — to its end, solid. */
  const drawn = $derived.by(() => {
    const d = draw; if (!d?.to) return null; const e = stage.end(d.id, d.side === 'in' ? 'in' : d.exit, where); if (!e) return null;
    const on = d.over && !d.why ? stage.end(d.over, d.side === 'in' ? d.end : 'in', where) : null, p = on ?? d.to, [from, to] = d.side === 'out' ? [d.id, d.over] : [d.over, d.id];
    // (over a step that stands before: the way it will take, below the cards)
    if (on && g && goesBack(g, from, to)) { const [a, b] = d.side === 'out' ? [e, on] : [on, e], low = Math.max(...[...where].map(([id, q]) => (q.x < Math.max(a.x, b.x) + 30 && Math.min(a.x, b.x) - 30 < q.x + CARD_W ? q.y + stage.height(id) : -Infinity))); return { d: ring(a, b, low + RING_GAP).d, state: 'yes' }; }
    return { d: d.side === 'out' ? line(e, [], p, CARD_W) : line(p, [], e, CARD_W), state: d.over ? (d.why ? 'no' : 'yes') : '' };
  });

  // ---------- the hand
  type On = 'canvas' | 'card' | 'end' | 'plus' | 'ring' | 'arrow' | 'cross' | 'field' | 'bar';
  interface Under { on: On; id: string; side: 'in' | 'out'; exit: Exit; el: Element }
  interface Hand { what: 'press' | 'pan' | 'card' | 'wire' | 'pinch'; pointer: number; finger: boolean; u: Under; p0: Pt; at: Pt; v0: View; far: number; from: Pt; others: Box[]; dist: number; mid: Pt }
  let hand: Hand | null = null, eat = false, quiet = false, justShut = '', stays = ''; const down = new Map<number, Pt>();
  /** so long a finger holds the chosen card before it goes with it: a swipe that begins on a card moves the canvas, whatever card that is */
  const LIFT = 300; let liftT: ReturnType<typeof setTimeout> | undefined;
  const local = (e: { clientX: number; clientY: number }): Pt => { const r = root.getBoundingClientRect(); return { x: e.clientX - r.left, y: e.clientY - r.top }; };

  /** The ends and the "+" that a finger can hit: 44 px on the glass each, the nearest wins where they lie over each other. Ends — of the chosen card alone. */
  function marks(): (Pt & { r: number; u: Omit<Under, 'el'> })[] {
    const v = stage.view, l: (Pt & { r: number; u: Omit<Under, 'el'> })[] = [], s = f.sel && !locked && g ? stepOf(g, f.sel) : null;
    const add = (p: Pt | null, u: Omit<Under, 'el'>) => { if (p) l.push({ ...toGlass(v, p), r: 22, u }); };
    if (s) { if (s.kind !== 'start') add(stage.end(s.id, 'in', where), { on: 'end', id: s.id, side: 'in', exit: '' }); for (const exit of exitsOf(s.kind)) add(stage.end(s.id, exit, where), { on: 'end', id: s.id, side: 'out', exit }); }
    if (pluses) for (const w of wires) if (!w.back) add(w.plus, { on: 'plus', id: w.key, side: 'out', exit: '' });
    if (near && !locked) for (const w of wires) if (w.back) for (const x of [-34, 0, 34]) add({ x: pillAt(w).x + x, y: w.plus.y }, { on: 'ring', id: w.key, side: 'out', exit: '' }); return l;
  }
  function under(e: { target: EventTarget | null }, p: Pt, finger: boolean): Under {
    const el = e.target as Element, id = el.closest<HTMLElement>('[data-step]')?.dataset.step ?? '', hit = (on: On, id = '', side: 'in' | 'out' = 'out', exit: Exit = ''): Under => ({ on, id, side, exit, el });
    if (el.closest('[data-bar]')) return hit('bar'); if (id && el.closest('input, textarea, select, [data-pop]')) return hit('field', id);
    if (finger) { const m = nearest(p, marks()); if (m) return { ...m.u, el }; }
    const end = finger ? undefined : el.closest<HTMLElement>('[data-end]')?.dataset.end; if (end && id) return hit('end', id, end === 'in' ? 'in' : 'out', end === 'yes' || end === 'no' ? end : '');
    const x = el.closest<HTMLElement>('[data-cut]')?.dataset.cut; if (x) return hit('cross', x); const plus = el.closest<HTMLElement>('[data-plus]')?.dataset.plus; if (plus) return hit('plus', plus); const pill = el.closest<HTMLElement>('[data-circle]')?.dataset.circle; if (pill) return hit('ring', pill);
    if (id) return hit('card', id); const a = el.closest<SVGElement>('[data-arrow]')?.dataset.arrow; return a ? hit('arrow', a) : hit('canvas');
  }

  /** What a tap opens may come under the finger, and the browser sends the click of a tap after it: it is kept back for what the canvas has done itself. (The end of a touch is told to
   *  the element it began on, and to nobody else when that one is gone by then: so it is asked for there too.) */
  const hush = (e: Event) => { if (quiet && e.cancelable) e.preventDefault(); quiet = false; };
  /** the parts of a card that live by their click: its buttons and the rows with a menu */
  const CLICKS = 'button, [data-part]:not([data-text], [data-part="when"], [data-part="name"])';
  function press(e: PointerEvent) {
    eat = quiet = false; const p = local(e), finger = e.pointerType === 'touch', u = under(e, p, finger); if (finger) e.target?.addEventListener('touchend', hush, { passive: false, once: true }); if (u.on === 'bar' || u.on === 'field' || (e.pointerType === 'mouse' && e.button !== 0 && e.button !== 1)) return;
    // (a row or a button of the card a text is written in: shut now, the text would take the row away from under the pointer before the press is over)
    justShut = open ? `${open.id}|${open.key}` : ''; stays = !finger && u.on === 'card' && u.id === writes && u.el.closest(CLICKS) ? u.id : ''; if (!stays) shut(); clearTimeout(liftT); lifted = ''; stage.halt(); down.set(e.pointerId, p); holding = true; if (down.size > 2) return;
    if (down.size === 2) { cancel(); hand = { ...newHand(e, p, u, finger), what: 'pinch', ...two() }; for (const id of down.keys()) take(id); moved(); panning = true; return; }
    const h = hand = newHand(e, p, u, finger); if (e.button === 1) { e.preventDefault(); begin(hand, 'pan'); }
    if (finger && !locked && u.on === 'card' && f.sel === u.id) liftT = setTimeout(() => { if (hand === h && h.what === 'press') lifted = u.id; }, LIFT);
  }
  const newHand = (e: PointerEvent, p: Pt, u: Under, finger: boolean): Hand => ({ what: 'press', pointer: e.pointerId, finger, u, p0: p, at: p, v0: stage.view, far: finger ? 8 : 4, from: p, others: [], dist: 1, mid: p });
  const two = () => { const [a, b] = [...down.values()]; return { dist: Math.max(1, Math.hypot(a.x - b.x, a.y - b.y)), mid: { x: (a.x + b.x) / 2, y: (a.y + b.y) / 2 } }; };
  const take = (id: number) => { try { root.setPointerCapture(id); } catch { /* the pointer is gone already */ } };

  /** The press has moved: now it is known what it is. */
  function begin(h: Hand, what?: 'pan') {
    const u = h.u; clearTimeout(liftT); take(h.pointer); why = null; hover = null; touched(); shut();
    h.what = what ?? (locked ? 'pan' : u.on === 'end' ? 'wire' : u.on === 'card' && (!h.finger || lifted === u.id) && stage.places.has(u.id) ? 'card' : 'pan');
    if (h.what === 'pan') { panning = true; stage.moved(); return; }
    if (h.what === 'wire') { draw = begins(u.id, u.side, u.exit); arrow = ''; }
    // (the ways around the cards belong to cards that arrange themselves: these are about to stand where they are put)
    else { if (!locked && f.sel !== u.id) choose(u.id); stage.put(stage.goals, new Map()); h.from = stage.places.get(u.id)!; h.others = stage.others(u.id); }
    // held at the edge, the canvas goes on. Not where the press began — the first and the last card stand at the edge by themselves — until the hand has left that edge or goes
    // on towards it, and not while an arrow is over a card: it would run away from under it
    const n0 = nudge(h.p0, stage.w, stage.h), on = { x: !n0.x, y: !n0.y };
    stage.hold((ms) => {
      if (hand !== h) return false; const n = nudge(h.at, stage.w, stage.h); for (const a of ['x', 'y'] as const) if (!n[a] || Math.abs(n[a]) > Math.abs(n0[a]) + 3) on[a] = true;
      const x = on.x && !draw?.over ? n.x : 0, y = on.y && !draw?.over ? n.y : 0; if (x || y) { stage.view = { ...stage.view, x: stage.view.x + x * ms / 16, y: stage.view.y + y * ms / 16 }; carry(h); } return true;
    });
  }
  /** What is in the hand goes where the pointer is. */
  function carry(h: Hand) {
    if (h.what === 'pan') stage.view = { ...h.v0, x: h.v0.x + h.at.x - h.p0.x, y: h.v0.y + h.at.y - h.p0.y };
    else if (h.what === 'wire') drawTo(h);
    else if (h.what === 'card') { const id = h.u.id, a = toWorld(h.v0, h.p0), b = toWorld(stage.view, h.at), s = snap({ x: h.from.x + b.x - a.x, y: h.from.y + b.y - a.y, w: CARD_W, h: stage.height(id) }, h.others, stage.view.k); drag = { id, x: s.x, y: s.y }; guides = s.guides; }
  }
  function move(e: PointerEvent) {
    // (the button was let go where nobody has told us of it)
    if (e.pointerType === 'mouse' && !e.buttons && down.has(e.pointerId)) return lost(e);
    if (!down.has(e.pointerId)) { if (e.pointerType === 'mouse' && !hand) point(e); return; } const p = local(e), h = hand; down.set(e.pointerId, p); if (!h) return;
    if (h.what === 'pinch') { if (down.size < 2) return; const n = two(), v = zoomAt(h.v0, h.mid, h.v0.k * n.dist / h.dist); stage.view = { ...v, x: v.x + n.mid.x - h.mid.x, y: v.y + n.mid.y - h.mid.y }; return; }
    if (h.pointer !== e.pointerId) return; h.at = p; if (h.what === 'press') { if (Math.hypot(p.x - h.p0.x, p.y - h.p0.y) < h.far) return; begin(h); } carry(h);
  }
  function release(e: PointerEvent) {
    if (!down.delete(e.pointerId)) return; const h = hand, up = lifted; clearTimeout(liftT); lifted = ''; if (!down.size) holding = false; if (!h) { quiet = e.pointerType === 'touch'; return; }
    // (the click comes right after this: then the text is shut, if what was pressed has not done so)
    if (stays) { const id = stays; stays = ''; setTimeout(() => { if (writes === id) shut(); }); }
    // one of two fingers is lifted: the other one goes on moving the canvas, from where it is
    if (h.what === 'pinch') { eat = true; const [rest] = down; if (rest) { hand = { ...h, what: 'pan', pointer: rest[0], p0: rest[1], at: rest[1], v0: stage.view }; panning = true; } else { hand = null; panning = false; } return; }
    if (h.pointer !== e.pointerId) return; hand = null; panning = false;
    // (held and let go where it was: it is put down again, and nothing else)
    if (h.what === 'press' && up) { quiet = true; return; }
    if (h.what === 'press') { if (h.finger && (h.u.on !== 'card' || !h.u.el.closest(CLICKS))) { quiet = true; root.focus({ preventScroll: true }); } return tap(h.u, h.p0, e); } eat = true; if (h.what === 'card') drop(); else if (h.what === 'wire') loose(h);
  }
  /** The card stays where it was let go; the first one that is pulled fixes the places of all. */
  function drop() {
    const d = drag; drag = null; guides = []; if (!d) return; const first = !g?.placed, at = new Map(stage.places).set(d.id, d); stage.put(at);
    f.place(first ? Object.fromEntries([...at].map(([id, p]) => [id, [p.x, p.y]])) : { [d.id]: [d.x, d.y] }); if (first && g?.placed && !warned.has(f.id)) { warned.add(f.id); toast(t('fl.c.placed'), 'info', { label: t('fl.c.tidy'), run: tidy }); }
    // (it could not be kept — the workflow is gone, or opened read-only meanwhile: the card goes back)
    stage.layout();
  }
  /** An arrow is let go: on a card, or on the empty canvas — a kind is asked for there, and the new card has its end where the pointer was. */
  function loose(h: Hand) {
    const d = draw; if (!d?.to) { draw = null; return; } why = null; if (d.over) { const a = arrowTo(d, d.over, d.to); if (d.why) draw = null; else join(a.from, a.exit, a.to, h.at); return; }
    draw = { ...d, held: true }; const y = d.to.y - HEIGHT.agent / 2; onadd(d.side === 'out' ? { from: d.id, exit: d.exit, at: { x: d.to.x, y } } : { to: d.id, at: { x: d.to.x - CARD_W, y } }, pinned(h.at));
  }
  /** Everything is back where it was: Escape, a pointer that was taken away, a second finger. */
  function cancel() { const h = hand; clearTimeout(liftT); lifted = ''; if (h && h.what !== 'press') { if (h.what === 'card') eat = true; hand = null; } drag = null; guides = []; panning = false; if (draw) draw = null; why = null; if (stage.ready) stage.layout(); }
  function lost(e: PointerEvent) { if (!down.delete(e.pointerId)) return; if (!down.size) holding = false; if (hand) { const pan = hand.what === 'pan' || hand.what === 'pinch'; cancel(); hand = null; if (!pan) eat = true; } }
  /** An empty element of 1 px where a menu is to stand. */
  function pinned(p: Pt): HTMLElement { pin.style.left = `${p.x}px`; pin.style.top = `${p.y}px`; return pin; }

  /** A press that did not move. */
  function tap(u: Under, p: Pt, e: PointerEvent) {
    why = null; const d = draw;
    if (d) {
      if (u.on === 'end' && u.id === d.id && u.side === d.side && u.exit === d.exit) { draw = null; return; }
      if (u.on === 'end' || u.on === 'card') { const a = arrowTo(d, u.id, u.on === 'end' && u.side === 'out' ? stage.end(u.id, u.exit) ?? undefined : undefined); eat = true; join(a.from, a.exit, a.to, { x: p.x + 14, y: p.y + 14 }); return; } draw = null;
    }
    if (u.on === 'canvas') { choose(null); onrest?.(); } else if (u.on === 'ring') { choose(null); turn_(u.id); } else if (u.on === 'arrow') { choose(null); arrow = u.id; } else if (u.on === 'cross') cut(u.id);
    else if (u.on === 'plus') { const w = wire(u.id), el = root.querySelector<HTMLElement>(`[data-plus="${CSS.escape(u.id)}"]`); f.follow = false; arrow = ''; hover = null; if (w && el) onadd({ arrows: [w.a] }, el); }
    else if (u.on === 'end') { f.follow = false; arrow = ''; draw = begins(u.id, u.side, u.exit); } else if (u.on === 'card') tapCard(u.id, u.el, e);
  }
  function tapCard(id: string, el: Element, e: PointerEvent) {
    const again = f.sel === id, on = (x: string) => el.closest<HTMLElement>(x), run = !!f.run && f.run.state !== 'skipped'; choose(id); if (coarse) return onopen(id); if (on('button')) return;
    if (on('[data-name]') && !locked && (again || !run)) return show(id, 'name');
    // (a run is shown: what is no field of the card — the line above it, its frame, what stands in its foot — tells what the step did)
    if (run && (locked || !on('[data-part]'))) return onopen(id); if (locked) return;
    const text = on('[data-text]'); if (text) return show(id, text.dataset.part!, letterAt(text, e.clientX, e.clientY)); if (on('[data-part="when"]') && justShut !== `${id}|when`) show(id, 'when');
  }

  /** The mouse moves with nothing in the hand: at an arrow a cross goes with it, 16 px from the ends and 24 from "+"; on a short one it stands beside "+", on the pointer's side. */
  function point(e: PointerEvent) {
    if (locked || draw || e.buttons || menu.open) return; const el = e.target as Element, p = local(e), key = el.closest<SVGElement>('[data-arrow]')?.dataset.arrow ?? el.closest<HTMLElement>('[data-plus]')?.dataset.plus ?? '', h = hover;
    if (key) { const side = h?.key === key ? h.side : 0, c = crossAt(key, p, side); hover = c && { key, ...c }; return; } if (!h) return; if (el.closest('[data-cut]')) return;
    // (between the arrow and its cross there may be a finger's breadth of nothing: it does not go out there)
    if (el.closest('[data-step], [data-bar]') || Math.min(Math.hypot(h.at.x - p.x, h.at.y - p.y), far(h.key, p)) > 24) hover = null;
  }
  const paths = new Map<string, SVGPathElement>(); const path = (el: SVGPathElement, key: string) => { paths.set(key, el); return { destroy: () => { if (paths.get(key) === el) paths.delete(key); } }; };
  const along = (key: string): Pt[] => { const el = paths.get(key), n = el?.getTotalLength() ?? 0, v = stage.view, c = Math.min(120, Math.max(24, Math.round(n * v.k / 3))); return el && n ? Array.from({ length: c + 1 }, (_, i) => { const q = el.getPointAtLength(n * i / c); return toGlass(v, q); }) : []; };
  const far = (key: string, p: Pt) => along(key).reduce((m, q) => Math.min(m, Math.hypot(q.x - p.x, q.y - p.y)), Infinity);
  function crossAt(key: string, p: Pt, side: number): { at: Pt; side: number } | null {
    const l = along(key), w = wire(key); if (!l.length || !w) return null; const off = (q: Pt, r: Pt) => Math.hypot(q.x - r.x, q.y - r.y), plus = toGlass(stage.view, pillAt(w));
    const clear = w.back ? 70 * stage.view.k + 12 : pluses ? 24 : 0, room = l.filter((q) => off(q, l[0]) >= 16 && off(q, l.at(-1)!) >= 16 && off(q, plus) >= clear); if (room.length > 2) return { at: room.reduce((a, b) => (off(a, p) <= off(b, p) ? a : b)), side: 0 };
    const s = side || (p.y < plus.y ? -1 : 1); return { at: { x: plus.x, y: plus.y + (pluses ? 24 : 0) * s }, side: s };
  }

  function wheel(e: WheelEvent) {
    const near_ = e.ctrlKey || e.metaKey, field = (e.target as Element).closest<HTMLElement>('textarea, [data-pop]'); if (field && !near_ && field.scrollHeight > field.clientHeight + 1) return; e.preventDefault(); moved();
    const unit = e.deltaMode === 1 ? 16 : e.deltaMode === 2 ? stage.h : 1, y = e.deltaY * unit, v = stage.view;
    // (a notch of a wheel is 100 and more, a move of a pinch some units: one event changes the zoom by a fifth at most)
    if (near_) stage.view = zoomAt(v, local(e), v.k * 2 ** (-Math.max(-25, Math.min(25, y)) / 100)); else { const x = e.deltaX * unit, side = e.shiftKey && !x; stage.view = { ...v, x: v.x - (side ? y : x), y: v.y - (side ? 0 : y) }; }
    if (hand && (hand.what === 'card' || hand.what === 'wire')) carry(hand); hover = null;
  }

  // ---------- the menus
  const list = (el: HTMLElement, items: MenuItem[], search = '') => menu.show(el, items, search && items.length > 8 ? { search: true, placeholder: search } : {});
  // (a menu that stood on the canvas and is shut by a press has taken the focus with it: it comes back, and the keys go on working)
  let stoodHere = false;
  $effect(() => { const on = menu.open; untrack(() => { if (on) stoodHere = !!menu.anchor && root.contains(menu.anchor); else if (stoodHere) { stoodHere = false; void tick().then(() => { const a = document.activeElement; if (!menu.open && !open && (!a || a === document.body || a === pin)) focusCard(f.sel ?? ''); }); } }); });
  function cardMenu(id: string, el: HTMLElement) {
    const s = g && stepOf(g, id); if (!s) return; const chat = f.chat(id), items: MenuItem[] = []; if (chat && onchat) items.push({ icon: 'chat', label: t('item.openConv'), on: () => onchat?.(chat) });
    if (!locked) {
      if (s.kind !== 'start' && !into(g!, id).length) items.push({ icon: 'cornerUp', label: t('fl.m.after'), on: () => afterMenu(id, el) });
      if (s.kind !== 'start') items.push({ icon: 'copy', label: t('fl.m.copy'), on: () => copy(id) });
      for (const x of exitsOf(s.kind)) items.push({ icon: 'fork', label: t(x === 'yes' ? 'fl.m.connectYes' : x === 'no' ? 'fl.m.connectNo' : 'fl.m.connect'), on: () => joinMenu(id, x, el) });
      if (s.kind !== 'start') items.push({ sep: true }, { icon: 'trash', label: t('fl.m.del'), danger: true, on: () => remove(id, false) });
    }
    if (items.length) list(el, items);
  }
  /** "Connect with…": every arrow can be made without a pointer, and taken away. */
  function joinMenu(id: string, exit: Exit, el: HTMLElement) {
    const l = connectItems(f, id, exit, order, (to, on) => { if (on) ontell?.(t('fl.c.joined', { from: nameOf(id), to: nameOf(to) })); focusCard(id); if (on) asksRound(id, exit, to); }); list(el, l, t('fl.m.connect'));
  }
  /** …and a step nothing leads to is put behind another one from its own menu, as from its settings. */
  function afterMenu(id: string, el: HTMLElement) { list(el, afterItems(f, id, (from) => { ontell?.(t('fl.c.joined', { from: nameOf(from), to: nameOf(id) })); focusCard(id); }), t('fl.m.after')); }
  function arrowMenu(key: string, el: HTMLElement) { const w = wire(key); if (w && !locked) list(el, [...(w.back ? [{ icon: 'undo', label: `${t('fl.ring.title')}…`, hint: ringWords(f, w.a), on: () => turn_(key) }] : []), { icon: 'plus', label: `${t('fl.c.insert')}…`, on: () => onadd({ arrows: [w.a] }, el) }, { icon: 'x', label: t(w.back ? 'fl.ring.cut' : 'fl.c.cut'), danger: true, on: () => cut(key) }]); }
  // (while the cards arrange themselves it goes where they put it, not "here")
  function canvasMenu(p: Pt) { const at = toWorld(stage.view, p), el = pinned(p); list(el, [...(locked ? [] : [{ icon: 'plus', label: `${t(g?.placed ? 'fl.c.addHere' : 'fl.add.title')}…`, on: () => onadd({ free: g?.placed ? { x: at.x, y: at.y + LINE_H } : null }, el) }, { icon: 'tidy', label: t('fl.c.tidy'), on: tidy }]), { icon: 'max', label: t('fl.c.fit'), on: () => stage.fit() }]); }
  function context(e: MouseEvent) {
    const p = local(e), u = under(e, p, false); if (u.on === 'field') return; e.preventDefault(); if (u.on === 'bar' || down.size || (e as PointerEvent).pointerType === 'touch') return; touched(); shut(); if (draw) draw = null;
    if (u.on === 'card' || u.on === 'end') { choose(u.id); focusCard(u.id); cardMenu(u.id, pinned(p)); } else if (u.on === 'arrow' || u.on === 'plus' || u.on === 'cross' || u.on === 'ring') { choose(null); arrow = u.id; arrowMenu(u.id, pinned(p)); } else canvasMenu(p);
  }

  // ---------- the keys: by their place, so they work in every layout; only while the canvas has the focus
  const ARROWS: Record<string, Pt> = { ArrowLeft: { x: -8, y: 0 }, ArrowRight: { x: 8, y: 0 }, ArrowUp: { x: 0, y: -8 }, ArrowDown: { x: 0, y: 8 } };
  let pushed = false;
  function keys(e: KeyboardEvent) {
    const at = e.target as HTMLElement, code = e.code, ctl = e.ctrlKey || e.metaKey, typing = at.matches('input, textarea, select'), done = () => { e.preventDefault(); e.stopPropagation(); };
    const card = at.closest<HTMLElement>('[data-step]')?.dataset.step ?? '', bar = !!at.closest('[data-bar]'), sel = card || f.sel;
    // (the name takes its Escape itself: the old one comes back)
    if (code === 'Escape') { if (at.matches('[data-part="name"]')) return; done(); return back(); } if (ctl && code === 'Enter') { done(); return onstart?.(); }
    const zoom = ctl && (code === 'Equal' || code === 'NumpadAdd' ? 1 : code === 'Minus' || code === 'NumpadSubtract' ? -1 : code === 'Digit0' || code === 'Numpad0' ? 0 : null);
    if (typeof zoom === 'number') { done(); moved(); return stage.zoom(zoom ? nextStep(stage.goal.k, zoom as 1 | -1) : 1, undefined, 120); }
    if (code === 'Tab' && !ctl && !e.altKey && card) return next(e, card, at); if (typing) return;
    if (!locked) {
      if (ctl && (code === 'KeyZ' || code === 'KeyY')) { done(); return turn(code === 'KeyY' || e.shiftKey ? 'redo' : 'undo'); } if (ctl && code === 'KeyD') { done(); if (sel && stepOf(g!, sel)?.kind !== 'start') copy(sel); return; }
      if (code === 'Delete' || code === 'Backspace') { if (sel || arrow) done(); if (sel) remove(sel, true); else if (arrow) cut(arrow); return; }
      if (e.shiftKey && !ctl && code === 'KeyT') { done(); return tidy(); }
      const by = ARROWS[code]; if (by && !ctl && !e.altKey && sel) { done(); return push(sel, by, e.shiftKey ? 4 : 1); }
    }
    if (e.shiftKey && !ctl && code === 'Digit1') { done(); touched(); return stage.fit(); }
    // (the browser tells of its own menu after the key is up, whatever was done at the press: that one is kept back)
    if (code === 'ContextMenu' || (e.shiftKey && code === 'F10')) { done(); const own = (x: Event) => x.preventDefault(); window.addEventListener('contextmenu', own, true); setTimeout(() => window.removeEventListener('contextmenu', own, true), 1000);
      // (a chosen step may have no card at this moment: deleted elsewhere, or of the present scheme while a past run is shown)
      const b = sel && stage.box(sel); if (b) cardMenu(sel, pinned(toGlass(stage.view, { x: b.x + 24, y: b.y + LINE_H + 12 }))); else canvasMenu({ x: stage.w / 2, y: stage.h / 2 }); return;
    }
    if (bar || !card) return; if ((code === 'Enter' || code === 'NumpadEnter' || code === 'Space') && !ctl) {
      if (at.dataset.step) { if (code === 'Space') return; done(); if (coarse || locked) onopen(card); else enter(card, 0); } else if (at.dataset.part) { done(); if (at.dataset.part === 'when') { if (open?.key === 'when') shut(); else show(card, 'when'); } else at.click(); }
    }
  }
  /** Escape: one thing at a time. */
  function back() {
    if (open) { const id = open.id; shut(); return void tick().then(() => focusCard(id)); } if (hand && hand.what !== 'press') return cancel(); if (draw) { draw = null; why = null; return; }
    if (f.sel || arrow) { choose(null); root.focus({ preventScroll: true }); return; } onleave?.();
  }
  function turn(way: 'undo' | 'redo') { cancel(); if (f[way]()) ontell?.(t(way === 'undo' ? 'fl.undo' : 'fl.redo')); }
  /** A card pushed by the keys: one step of undo until the key is up. */
  function push(id: string, by: Pt, n: number) {
    stage.settle(); const p = stage.places.get(id); if (!p) return; const at = new Map(stage.places).set(id, { x: p.x + by.x * n, y: p.y + by.y * n }), first = !g?.placed; f.follow = false; stage.put(at, new Map());
    const q = at.get(id)!; f.place(first ? Object.fromEntries([...at].map(([k, v]) => [k, [v.x, v.y]])) : { [id]: [q.x, q.y] }, 'keys'); pushed = true; if (!stage.whole(id)) stage.show(id, false);
  }
  function keyup(e: KeyboardEvent) { if (pushed && ARROWS[e.code]) { pushed = false; f.seal(); } }
  /** the places Tab stops at in a card */
  const stops = (id: string) => [...(stage.node(id)?.querySelectorAll<HTMLElement>('[data-part]:not([data-part="name"]), [data-foot] button') ?? [])].filter((x) => !x.closest('[inert]') && !(x as HTMLButtonElement).disabled);
  function enter(id: string, n: number) { const el = stops(id).at(n); if (!el) return focusCard(id); if (el.matches('[data-text]')) show(id, el.dataset.part!); else { shut(); void tick().then(() => (stops(id).at(n) ?? stage.node(id))?.focus({ preventScroll: true })); } }
  /** Tab: on a card to the next card, inside it through its fields and rows; after the last one out of the canvas. */
  function next(e: KeyboardEvent, id: string, at: HTMLElement) {
    const way = e.shiftKey ? -1 : 1, box = at.closest('[data-pop]');
    if (box) { const l = [...box.querySelectorAll<HTMLElement>('input, select, button, textarea')].filter((x) => x.getClientRects().length); if (at !== (way > 0 ? l.at(-1) : l[0])) return; }
    e.stopPropagation(); const own = at.dataset.step === id, l = stops(id), i = own ? -1 : box ? l.findIndex((x) => x.dataset.part === 'when') : l.findIndex((x) => x === at || x.contains(at));
    if (!own && l[i + way]) { e.preventDefault(); return enter(id, i + way); } if (!own && way < 0) { e.preventDefault(); shut(); return void tick().then(() => focusCard(id)); }
    const to = order[order.indexOf(id) + way]; if (!to) { shut(); return; } e.preventDefault(); shut(); choose(to); void tick().then(() => { focusCard(to); if (!stage.whole(to)) stage.show(to, false); });
  }
  /** the canvas is entered by Tab: the card that has the focus is the chosen one */
  function focused(e: FocusEvent) { const el = e.target as HTMLElement, id = el.dataset?.step; if (id && id !== f.sel && !holding && el.matches(':focus-visible')) { choose(id); if (!stage.whole(id)) stage.show(id, false); } }

  // ---------- the bars
  const percent = $derived(Math.round(stage.view.k * 100));
  /** "+ Step" always joins: right behind the chosen card, else at the end of the chain, before the message it ends with (graph.ts `behind`, `atEnd`). A step alone
  comes from the menu of the canvas. */
  function addStep(e: MouseEvent) { if (g) onadd((f.sel && behind(g, f.sel)) || atEnd(g) || { free: null }, e.currentTarget as HTMLElement); }
  const step = (way: 1 | -1) => { moved(); stage.zoom(nextStep(stage.goal.k, way), undefined, 120); };
  /** The bar of the chosen card: above its line; below the card where there is no room or another card stands, if that is any better. Not while something of it is open or in the hand. */
  const tool = $derived.by(() => {
    const id = f.sel, v = stage.view, p = id ? where.get(id) : undefined, s = id && g ? stepOf(g, id) : null, off = coarse || !!open || !!drag || !!draw || !stage.ready, chat = id ? f.chat(id) : '', w = stage.w, h = stage.h; if (off || !id || !p || !s) return null;
    const own = !locked && s.kind !== 'start', n = (own ? 2 : 0) + (chat ? 1 : 0); if (!n) return null; const wide = n * 34 + 8, top = toGlass(v, { x: p.x + CARD_W / 2, y: p.y - LINE_H }), foot = toGlass(v, { x: p.x, y: p.y + stage.height(id) }).y; if (foot < 0 || top.y > h || foot === top.y || top.x < -CARD_W * v.k / 2 || top.x > w + CARD_W * v.k / 2) return null;
    const x = Math.round(Math.max(8, Math.min(w - wide - 8, top.x - wide / 2))), over = Math.round(top.y - 52), below = Math.round(foot + 12);
    const covers = (y: number) => [...where].some(([k, q]) => { const a = toGlass(v, { x: q.x, y: q.y - LINE_H }), b = toGlass(v, { x: q.x + CARD_W, y: q.y + stage.height(k) }); return k !== id && a.x < x + wide && x < b.x && a.y < y + 40 && y < b.y; });
    // (nowhere — a card as high as the canvas: its menu and the keys do the same)
    const up = over >= 8, under_ = below <= h - 104; if (!up && !under_) return null; return { id, own, chat, x, y: up && (!covers(over) || !under_ || covers(below)) ? over : below };
  });
  const guideAt = (l: Guide) => { const v = stage.view, a = toGlass(v, { x: l.x ?? l.from, y: l.y ?? l.from }), b = toGlass(v, { x: l.x ?? l.to, y: l.y ?? l.to }); return `left:${Math.round(a.x)}px;top:${Math.round(a.y)}px;width:${l.x === undefined ? b.x - a.x : 1}px;height:${l.y === undefined ? b.y - a.y : 1}px`; };
  const dots = $derived.by(() => { const { x, y, k } = stage.view; let s = 20; while (s * k < 14) s *= 2; return `background-size:${s * k}px ${s * k}px;background-position:${x}px ${y}px`; });
  /** under a finger: the two things that can be done with the chosen arrow, over its "+" */
  let pairW = $state(280);
  const pair = $derived.by(() => { const w = coarse && arrow && !locked ? wire(arrow) : null, wide = pairW, right = stage.w; if (!w) return null; const p = toGlass(stage.view, pillAt(w)); return { w, x: Math.max(8, Math.min(right - wide - 8, p.x - wide / 2)), y: p.y - 74 >= 8 ? p.y - 74 : p.y + 26 }; });
</script>

<script module lang="ts">
  /** the workflows whose owner has been told once that the cards stay where they are put */
  const warned = new Set<string>();
</script>

<svelte:window onfocus={() => (awake = true)} onblur={() => (awake = false)} />
<!-- svelte-ignore a11y_no_noninteractive_element_interactions, a11y_no_noninteractive_tabindex -->
<div class="fl-canvas" class:fl-coarse={coarse} class:fl-pan={panning} class:fl-pull={!!drag} class:fl-draws={!!draw?.to} class:fl-asleep={!awake} class:fl-tiny={far_} bind:this={root} role="region" tabindex="-1" aria-label={t('fl.c.canvas', { name: f.row?.name ?? '' })} data-flow-canvas style:--fl-z={stage.z}
  onpointerdown={press} onpointermove={move} onpointerup={release} onpointercancel={lost} onpointerleave={() => { if (!down.size) hover = null; }} oncontextmenu={context} onkeydowncapture={keys} onkeyup={keyup} onfocusin={focused} onfocusout={() => { if (pushed) { pushed = false; f.seal(); } }}
  onmousedown={(e) => { if (e.button === 1 || stays) e.preventDefault(); }} onclickcapture={(e) => { if (eat && e.detail) { eat = false; e.stopPropagation(); e.preventDefault(); } }}>
  <div class="fl-dots" style={dots}></div>
  <div class="fl-world" class:fl-unseen={!stage.ready} style:transform="translate({stage.view.x}px, {stage.view.y}px) scale({stage.view.k})">
    <svg class="fl-lines" aria-hidden="true">
      {#each wires as w (w.key)}
        <g data-arrow={w.key} data-back={w.back ? '' : undefined} data-went={went.get(w.key)} class:fl-sel={arrow === w.key} class:fl-hot={hover?.key === w.key}>
          <path class="fl-hit" d={w.d} use:path={w.key} /><path class="fl-wire" d={w.d} />
          {#if w.a.exit}<text data-word={w.a.exit} x={w.from.x + 12} y={w.from.y - 6}>{t(`fl.sp.${w.a.exit}`)}</text>{/if}
        </g>
      {/each}
    </svg>
    <!-- (an arrow back says of itself how many times, and in a run which time it is: the pill in the middle of its long part) -->
    {#each wires.filter((w) => w.back) as w (w.key)}<div class="fl-ring" class:fl-sel={arrow === w.key} class:fl-still={locked} role="button" tabindex="-1" data-circle={w.key} data-went={ringTone(f, w.a) || undefined} aria-label="{backTo(g, w.a)}: {ringWords(f, w.a)}" title={backTo(g, w.a)} style:transform="translate({pillAt(w).x}px, {w.plus.y}px) translate(-50%, -50%)"><i aria-hidden="true">↺</i>{ringWords(f, w.a)}</div>{/each}
    {#if pluses}{#each wires.filter((w) => !w.back) as w (w.key)}<div class="fl-plus" role="button" tabindex="-1" data-plus={w.key} aria-label={t('fl.c.insert')} title={t('fl.c.insert')} style:transform="translate({w.plus.x}px, {w.plus.y}px)"><Icon name="plus" size="s" /></div>{/each}{/if}
    {#each steps as s (s.id)}
      {@const p = where.get(s.id)}{@const look = looks.get(s.id) ?? REST}{@const no = draw ? draw.may.get(s.id) ?? null : null}{@const mine = f.sel === s.id}
      <div class="fl-card" class:fl-chosen={mine} class:fl-held={drag?.id === s.id || lifted === s.id} class:fl-lifted={lifted === s.id} class:fl-opened={open?.id === s.id} class:fl-told={told === s.id && !['work', 'wait', 'fail'].includes(look.tone)} class:fl-lit={stage.lit === s.id} class:fl-fresh={stage.fresh.has(s.id)} class:fl-pale={!!draw && draw.id !== s.id && !!no && draw.over !== s.id} class:fl-refused={!!draw && draw.over === s.id && !!draw.why} class:fl-takes={!!draw && draw.over === s.id && !draw.why}
        class:fl-unseen={!p} use:stage.card data-step={s.id} data-kind={s.kind} data-tone={look.tone} role="group" tabindex={seat === s.id ? 0 : -1} aria-label={g ? cardWords(g, s, look) : ''} style:transform="translate({p?.x ?? 0}px, {p?.y ?? 0}px)">
        <FlowCard {f} {s} {look} {coarse} open={open?.id === s.id ? open.key : null} caret={open?.id === s.id ? open.caret : null} onpart={(key, caret) => part(s.id, key, caret ?? null)} onopen={() => onopen(s.id)} onchat={f.chat(s.id) && onchat ? () => onchat?.(f.chat(s.id)) : undefined} />
        {#if far_}{@const state = look.mark && look.mark !== 'spin' && look.mark !== 'wait'}<div class="fl-far" class:fl-least={stage.z < 0.34} data-far data-tone={look.tone} aria-hidden="true">{#if state || stage.z >= 0.34}<Icon name={state ? look.mark : iconOf(s)} />{/if}<b>{stepName(s)}</b></div>{/if}
        {#if !locked}{@render ends(s, mine, no)}{/if}
      </div>
    {/each}
    <!-- (over the cards: it is in the hand, and it would come and go behind those it passes) -->
    {#if drawn}<svg class="fl-lines fl-drawing" aria-hidden="true"><path class="fl-wire fl-drawn" d={drawn.d} data-drawn data-can={drawn.state || undefined} /></svg>{/if}
  </div>
  <div class="fl-over">
    {#each guides as l, i (i)}<i class="fl-hair" style={guideAt(l)}></i>{/each}
    {#if tool}{@const at = tool}<div class="fl-tool" data-bar data-tool role="toolbar" aria-label={nameOf(at.id)} style="left:{at.x}px;top:{at.y}px">
      {#if at.own}<button class="icon ghost" title={t('fl.m.copy')} aria-label={t('fl.m.copy')} onclick={() => copy(at.id)}><Icon name="copy" size="s" /></button>{/if}
      {#if at.chat}<button class="icon ghost" title={t('item.openConv')} aria-label={t('item.openConv')} onclick={() => onchat?.(at.chat)}><Icon name="chat" size="s" /></button>{/if}
      {#if at.own}<button class="icon ghost danger" title={t('fl.m.del')} aria-label={t('fl.m.del')} onclick={() => remove(at.id, false)}><Icon name="trash" size="s" /></button>{/if}</div>{/if}
    {#if hover}{@const h = hover}<div class="fl-cross" role="button" tabindex="-1" data-cut={h.key} aria-label={t('fl.c.cut')} title={t('fl.c.cut')} style="left:{h.at.x}px;top:{h.at.y}px"><Icon name="x" size="s" /></div>{/if}
    {#if pair}{@const { w, x, y } = pair}<div class="fl-tool fl-two" data-bar data-tool-arrow role="toolbar" bind:offsetWidth={pairW} style="left:{x}px;top:{y}px">
      <button class="ghost" onclick={(e) => onadd({ arrows: [w.a] }, e.currentTarget)}><Icon name="plus" size="s" />{t('fl.c.insert')}</button><button class="ghost danger" onclick={() => cut(w.key)}><Icon name="x" size="s" />{t(w.back ? 'fl.ring.cut' : 'fl.c.cut')}</button></div>{/if}
    {#if why}<div class="fl-why" class:fl-fine={why.fine} data-why style="left:{Math.max(8, Math.min(stage.w - 256, why.at.x))}px;top:{Math.max(8, Math.min(stage.h - 72, why.at.y))}px">{why.words}</div>{/if}
    <i class="fl-pin" bind:this={pin} tabindex="-1"></i>
  </div>
  <div class="fl-bar fl-tools" data-bar role="toolbar" aria-label={t('fl.view')}>
    <button class="icon ghost fl-z" title={t('fl.c.out')} aria-label={t('fl.c.out')} disabled={percent <= 25} onclick={() => step(-1)}><Icon name="minus" /></button>
    <button class="ghost fl-pc" title={t('fl.c.full', { n: percent })} aria-label={t('fl.c.full', { n: percent })} onclick={() => { moved(); stage.zoom(1, undefined, 160); }}>{percent} %</button>
    <button class="icon ghost fl-z" title={t('fl.c.in')} aria-label={t('fl.c.in')} disabled={percent >= 200} onclick={() => step(1)}><Icon name="plus" /></button><i class="fl-sep fl-pc-sep"></i>
    <button class="icon ghost" data-fit title={t('fl.c.fit')} aria-label={t('fl.c.fit')} onclick={() => { touched(); stage.fit(); }}><Icon name="max" /></button>
    {#if !locked}<button class="ghost fl-tidy" data-tidy title={t('fl.c.tidy')} aria-label={t('fl.c.tidy')} onclick={() => { touched(); tidy(); }}><Icon name="tidy" /><span>{t('fl.c.tidy')}</span></button><i class="fl-sep"></i>
      <button class="icon ghost" data-undo title={t('fl.undo')} aria-label={t('fl.undo')} disabled={!f.canUndo} onclick={() => turn('undo')}><Icon name="undo" /></button><button class="icon ghost" data-redo title={t('fl.redo')} aria-label={t('fl.redo')} disabled={!f.canRedo} onclick={() => turn('redo')}><Icon name="redo" /></button>{/if}
  </div>
  <!-- (not over a run, as "+" on the arrows: what is added is not in it, and the brightest button would be the one that has nothing to do with what is seen) -->
  {#if !locked && !f.run}<div class="fl-bar fl-adds" data-bar><button class="primary" data-add aria-haspopup="menu" aria-label={t('fl.c.step')} onclick={addStep}><Icon name="plus" /><span>{t('fl.c.step')}</span></button></div>{/if}
  {#if f.savingWords}<div class="fl-saving" data-bar data-saving class:fl-bad={f.saving === 'away' || f.saving === 'refused'} role="status">{f.savingWords}</div>{/if}
</div>

{#snippet ends(s: Step, mine: boolean, no: Why | null)}
  {@const d = draw}{@const can = !!d && d.id !== s.id && !no}
  {#if s.kind !== 'start'}{@const wait = !!d && d.id === s.id && d.side === 'in'}<div class="fl-end fl-in" class:fl-used={wires.some((w) => w.a.to === s.id)} class:fl-hot={wait || (can && d!.side === 'out')} class:fl-mine={mine} role="button" tabindex="-1" data-end="in" aria-hidden="true" style:top="{stage.height(s.id) / 2}px"><i></i></div>{/if}
  {#each exitsOf(s.kind) as x (x)}{@const wait = !!d && d.id === s.id && d.side === 'out' && d.exit === x}{@const y = (x ? stage.sizes.get(s.id)?.[x] : undefined) ?? stage.height(s.id) / 2}
    <div class="fl-end" class:fl-used={wires.some((w) => w.a.from === s.id && w.a.exit === x)} data-back-out={wires.some((w) => w.back && w.a.from === s.id && w.a.exit === x) ? '' : undefined} class:fl-hot={wait || (can && d!.side === 'in')} class:fl-mine={mine} role="button" tabindex="-1" data-end={x || 'out'} aria-hidden="true" style:top="{y}px"><i></i></div>{/each}
{/snippet}

<style>
  .fl-canvas { position: relative; flex: 1 1 0; min-width: 0; min-height: 0; overflow: hidden; overflow: clip; isolation: isolate; touch-action: none; user-select: none; -webkit-user-select: none; -webkit-touch-callout: none; background: var(--bg-0); container: flcanvas / inline-size; cursor: grab; outline: none; }
  .fl-canvas:focus-visible { outline: 2px solid rgb(var(--accent-rgb) / .55); outline-offset: -2px; }
  /* (the pointer is the canvas's own while something is pulled, and so is its look: a rule for everything inside would lay the styles of all cards out anew at the first move) */
  .fl-canvas:is(.fl-pan, .fl-pull) { cursor: grabbing !important; } .fl-canvas.fl-draws { cursor: crosshair; }
  /* (a layer of its own: its place is written on it alone — a variable on the canvas would be inherited by every card and lay them all out at each move) */
  .fl-dots { position: absolute; inset: 0; opacity: .3; background-image: radial-gradient(circle, var(--fg-3) 1px, transparent 1.4px); pointer-events: none; }
  .fl-world { position: absolute; left: 0; top: 0; width: 0; height: 0; transform-origin: 0 0; } .fl-unseen { visibility: hidden; }
  /* (under a finger the world is a picture of its own while it is moved: the phone's graphics chip moves it and nothing is drawn anew. Not with a mouse — on its screens the
     letters of such a picture are drawn thinner, and they would blink at the beginning and the end of every pull) */
  .fl-coarse.fl-pan .fl-world { will-change: transform; }
  /* ---- lines */
  .fl-lines { position: absolute; left: 0; top: 0; width: 1px; height: 1px; overflow: visible; z-index: 1; } .fl-lines path { fill: none; } .fl-lines.fl-drawing { z-index: 6; pointer-events: none; }
  .fl-hit { stroke: transparent; stroke-width: calc(14px / var(--fl-z)); pointer-events: stroke; cursor: pointer; } .fl-coarse .fl-hit { stroke-width: calc(28px / var(--fl-z)); }
  .fl-wire { stroke: color-mix(in srgb, var(--fg-3) 60%, transparent); stroke-width: 1.5; stroke-dasharray: 5 5; pointer-events: none; animation: march 1.2s steps(12) infinite; }
  @keyframes march { to { stroke-dashoffset: -10; } }
  .fl-coarse g:not([data-went="work"]) .fl-wire, .fl-asleep .fl-wire, g[data-went="wait"] .fl-wire { animation: none; }
  g:is([data-went="work"], [data-went="wait"]) .fl-wire { stroke: var(--accent); stroke-width: 2; } g[data-went="done"] .fl-wire { stroke: var(--fg-2); stroke-dasharray: none; animation: none; }
  g.fl-hot .fl-wire { stroke: var(--fg-1); } g.fl-sel .fl-wire { stroke: var(--accent); stroke-width: 2.5; stroke-dasharray: none; animation: none; }
  .fl-wire.fl-drawn { stroke: var(--accent); stroke-width: 2.5; } .fl-wire.fl-drawn[data-can="yes"] { stroke-dasharray: none; animation: none; } .fl-wire.fl-drawn[data-can="no"] { stroke: var(--bad); }
  text { font: 600 12px var(--font); pointer-events: none; paint-order: stroke; stroke: var(--bg-0); stroke-width: 4px; } text[data-word="yes"] { fill: var(--ok-text); } text[data-word="no"] { fill: var(--bad-text); }
  /* ---- "+" on an arrow */
  .fl-plus { position: absolute; left: -11px; top: -11px; width: 22px; height: 22px; z-index: 2; display: grid; place-items: center; border-radius: 50%; background: var(--bg-1); border: 1px solid var(--line-2); color: var(--fg-3); cursor: pointer; } .fl-plus :global(svg) { width: 12px; height: 12px; }
  @media (hover: hover) { .fl-plus:hover { border-color: var(--accent); color: var(--accent-text); } }
  /* ---- the pill of an arrow back */
  .fl-ring { position: absolute; left: 0; top: 0; z-index: 2; display: flex; align-items: center; gap: 5px; height: 26px; padding: 0 11px 0 9px; border: 1px solid var(--line-3); border-radius: 999px; background: var(--bg-1); color: var(--fg-2); font-size: 12.5px; line-height: 18px; white-space: nowrap; cursor: pointer; font-variant-numeric: tabular-nums; } .fl-ring > i { font-style: normal; font-size: 14px; } .fl-ring.fl-still { cursor: default; }
  .fl-ring:is([data-went="work"], [data-went="wait"]), .fl-ring.fl-sel { border-color: var(--accent); color: var(--accent-text); background: color-mix(in srgb, var(--accent) 12%, var(--bg-1)); } .fl-ring[data-went="wait"] { border-color: var(--warn); color: var(--warn-text); background: color-mix(in srgb, var(--warn) 12%, var(--bg-1)); }
  @media (hover: hover) { .fl-ring:not(.fl-still):hover { border-color: var(--accent); color: var(--accent-text); } }
  .fl-tiny .fl-ring { font-size: calc(11px / var(--fl-z)); height: calc(20px / var(--fl-z)); padding: 0 calc(8px / var(--fl-z)); } .fl-tiny .fl-ring > i { font-size: 1em; }
  /* ---- cards */
  .fl-card { position: absolute; left: 0; top: 0; width: 240px; z-index: 3; outline: none; contain: layout style; } .fl-card.fl-chosen { z-index: 4; } .fl-card:is(.fl-held, .fl-opened) { z-index: 5; } .fl-card.fl-held { filter: drop-shadow(0 8px 14px rgb(0 0 0 / .28)); }
  /* (held long enough by a finger: it has risen, and goes with it) */
  .fl-card > :global(:is(.fl-cap, .fl-box)), .fl-card::after { transition: translate .12s ease-out; } .fl-card.fl-lifted > :global(:is(.fl-cap, .fl-box)), .fl-card.fl-lifted::after { translate: 0 -5px; }
  /* (the contents, not the box: through a pale box the dots and the lines would be seen) */
  .fl-card.fl-pale :global(:is(.fl-cap, .fl-box > *)) { opacity: .45; } .fl-card.fl-refused { --ring: var(--bad); } .fl-card.fl-takes { --ring: var(--accent); } .fl-card:is(.fl-refused, .fl-takes) > :global(.fl-box) { outline: 2px solid var(--ring); outline-offset: 1px; animation: none; }
  .fl-card:is(.fl-chosen, .fl-told, .fl-lit, :focus-visible)::after { content: ''; position: absolute; inset: -6px; border: 1.5px solid color-mix(in srgb, var(--accent) 75%, transparent); border-radius: calc(var(--r-3) + 6px); pointer-events: none; }
  .fl-card.fl-lit::after { animation: light 1s ease-out; } @keyframes light { 0%, 60% { border-color: var(--accent); box-shadow: 0 0 0 5px var(--accent-soft); } }
  /* ---- from far away: the name in letters of 12 px on the glass, in the middle of the box; what stood there keeps its place */
  .fl-tiny .fl-card > :global(.fl-cap), .fl-tiny .fl-card > :global(.fl-box > *) { visibility: hidden; }
  .fl-far { position: absolute; inset: 0; display: flex; align-items: center; justify-content: center; gap: .3em; padding: 0 .35em; overflow: hidden; font-size: calc(12px / var(--fl-z)); line-height: 1.15; color: var(--fg-1); pointer-events: none; } .fl-far > :global(svg) { flex: none; width: 1em; height: 1em; color: var(--fg-3); } .fl-far b { min-width: 0; font-weight: 600; overflow: hidden; overflow-wrap: anywhere; display: -webkit-box; -webkit-box-orient: vertical; -webkit-line-clamp: 3; line-clamp: 3; }
  /* (a card of 60 px on the glass: a word of nine letters has to fit it) */
  .fl-far.fl-least { font-size: calc(10.5px / var(--fl-z)); padding: 0 .15em; gap: .15em; }
  .fl-far[data-tone="done"] > :global(svg) { color: var(--ok-text); } .fl-far[data-tone="fail"] > :global(svg) { color: var(--bad-text); } .fl-far:is([data-tone="wait"], [data-tone="pause"]) > :global(svg) { color: var(--warn-text); } .fl-far[data-tone="work"] > :global(svg) { color: var(--accent-text); } .fl-far:is([data-tone="skip"], [data-tone="stop"], [data-tone="far"]) { opacity: .55; }
  /* ---- ends: 12 px to the eye, 20 on the glass to the mouse; under a finger the canvas finds them by itself (`marks`) */
  .fl-end { position: absolute; left: 100%; width: calc(20px / min(1, var(--fl-z))); height: calc(20px / min(1, var(--fl-z))); transform: translate(-50%, -50%); display: grid; place-items: center; cursor: crosshair; } .fl-end.fl-in { left: 0; }
  .fl-end i { width: 12px; height: 12px; border-radius: 50%; background: var(--bg-2); border: 2px solid var(--fg-3); transition: width .12s, height .12s; } .fl-end.fl-used i { background: var(--fg-3); }
  .fl-end.fl-hot i { width: 16px; height: 16px; border-color: var(--accent); background: var(--accent); } .fl-coarse .fl-end.fl-mine i { width: 16px; height: 16px; border-color: var(--accent); }
  @media (hover: hover) { .fl-end:hover i { width: 16px; height: 16px; border-color: var(--accent); } }
  /* ---- over the world, not scaled */
  .fl-over { position: absolute; inset: 0; z-index: 7; pointer-events: none; } .fl-hair { position: absolute; background: var(--accent); }
  .fl-card.fl-fresh { animation: appear .12s ease-out; }
  .fl-tool { position: absolute; display: flex; width: max-content; gap: 2px; padding: 3px; border: 1px solid var(--line-2); border-radius: 12px; background: var(--bg-1); box-shadow: var(--shadow-2); pointer-events: auto; cursor: default; animation: appear .12s ease-out; } .fl-tool.fl-two { padding: 1px; }
  @keyframes appear { from { opacity: 0; } }
  .fl-cross { position: absolute; width: 20px; height: 20px; margin: -10px 0 0 -10px; display: grid; place-items: center; border-radius: 50%; background: var(--bad); color: var(--bg-0); pointer-events: auto; cursor: pointer; animation: appear .12s ease-out; } .fl-cross :global(svg) { width: 12px; height: 12px; stroke-width: 2.5; }
  .fl-why { position: absolute; width: max-content; max-width: 240px; padding: 7px 10px; border: 1px solid var(--bad); border-radius: var(--r-2); background: var(--bg-1); color: var(--bad-text); font-size: 12.5px; line-height: 17px; box-shadow: var(--shadow-2); }
  .fl-why.fl-fine { border-color: var(--accent); color: var(--accent-text); }
  .fl-pin { position: absolute; width: 1px; height: 1px; outline: none; }
  /* ---- the bars */
  .fl-bar { position: absolute; z-index: 8; bottom: 12px; contain: layout style; display: flex; align-items: center; cursor: default; } .fl-bar.fl-tools { left: 12px; height: 40px; gap: 2px; padding: 3px; border: 1px solid var(--line-2); border-radius: 12px; background: var(--bg-1); box-shadow: var(--shadow-2); }
  .fl-bar.fl-tools button { height: 32px; } .fl-pc { min-width: 58px; padding: 0 6px; font-variant-numeric: tabular-nums; } .fl-sep { width: 1px; height: 20px; margin: 0 3px; background: var(--line-2); } .fl-tidy > :global(svg) { display: none; }
  .fl-bar.fl-adds { left: 50%; transform: translateX(-50%); } .fl-bar.fl-adds button { height: 40px; padding: 0 16px 0 12px; border-radius: 12px; box-shadow: var(--shadow-2); }
  .fl-saving { position: absolute; z-index: 8; right: 12px; bottom: 60px; max-width: min(420px, calc(100% - 24px)); padding: 2px 6px; font-size: 11.5px; color: var(--fg-3); background: var(--bg-0); cursor: default; overflow-wrap: anywhere; } .fl-saving.fl-bad { color: var(--warn-text); }
  @container flcanvas (max-width: 899.9px) { .fl-tidy { width: 32px; padding: 0; } .fl-tidy > :global(svg) { display: block; } .fl-tidy > span { display: none; } }
  @container flcanvas (max-width: 699.9px) { .fl-bar.fl-adds { left: auto; right: 12px; transform: none; } }
  @container flcanvas (max-width: 479.9px) { .fl-z { display: none; } }
  @container flcanvas (max-width: 379.9px) { .fl-pc, .fl-pc-sep { display: none; } .fl-bar.fl-adds button { width: 40px; padding: 0; } .fl-bar.fl-adds span { display: none; } }
  @media (pointer: coarse) { .fl-bar.fl-tools { height: auto; padding: 1px; } .fl-bar.fl-tools button, .fl-bar.fl-adds button { height: 44px; } }
  /* (buttons of 44 px: in the middle "+ Step" lay over the end of the other bar on a low lying Fold) */
  @media (pointer: coarse) { @container flcanvas (max-width: 979.9px) { .fl-bar.fl-adds { left: auto; right: 12px; transform: none; } } @container flcanvas (max-width: 899.9px) { .fl-tidy { width: 44px; } } }
  @media (prefers-reduced-motion: reduce) { .fl-wire, .fl-tool, .fl-cross, .fl-card.fl-fresh, .fl-card.fl-lit::after { animation: none; } .fl-end i, .fl-card > :global(:is(.fl-cap, .fl-box)), .fl-card::after { transition: none; } }
</style>
