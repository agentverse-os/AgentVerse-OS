// The scheme of a workflow without the screen: what leads where, what may be connected, the operations and their undoing.
// No imports, no runes, no clock: node runs it as it is.
export type Exit = '' | 'yes' | 'no';
/** `max` — it leads back: its circle may be gone round so many times at most, and `then` — `ask`, `stop`, `go` — is what is done behind that. */
export interface Arrow { from: string; to: string; exit: Exit; max?: number; then?: string; [key: string]: unknown }
export interface Step { id: string; kind: string; name?: string; x?: number; y?: number; [key: string]: unknown }
export interface Graph { v: number; placed: boolean; steps: Step[]; arrows: Arrow[]; [key: string]: unknown }

export const MAX = { steps: 30, arrows: 60 } as const;
export const keyOf = (a: Pick<Arrow, 'from' | 'exit' | 'to'>) => `${a.from}|${a.exit}|${a.to}`;
const RANK: Record<string, number> = { yes: 0, no: 1, '': 2 };
/** The ends at the right of a card, top to bottom. */
export const exitsOf = (kind: string): Exit[] => (kind === 'condition' ? ['yes', 'no'] : kind === 'send' ? [] : ['']);
export const stepOf = (g: Graph, id: string) => g.steps.find((s) => s.id === id) ?? null;
export const isBack = (a: Arrow): boolean => a.max !== undefined;
export const backs = (g: Graph): Arrow[] => g.arrows.filter(isBack);
const ahead = new WeakMap<Graph, Graph>();
/** The scheme without its circles: what leads on. Where the cards stand, what comes before what, the strip and the list are worked out of this one; the arrows back are drawn beside it. */
export function forth(g: Graph): Graph { let f = ahead.get(g); if (!f) ahead.set(g, (f = g.arrows.some(isBack) ? { ...g, arrows: g.arrows.filter((a) => !isBack(a)) } : g)); return f; }
/** What leaves a step on its way on: "yes", "no", then the rest, each in the order of the scheme. (An arrow back is no such way: `backs`.) */
export const out = (g: Graph, id: string) => forth(g).arrows.filter((a) => a.from === id).map((a, i) => ({ a, i })).sort((p, q) => RANK[p.a.exit] - RANK[q.a.exit] || p.i - q.i).map((x) => x.a);
export const into = (g: Graph, id: string) => forth(g).arrows.filter((a) => a.to === id);
/** A send that hangs beside a chain: one arrow in, not from a condition, and that step has other ways. */
export function hangs(g: Graph, id: string): boolean {
  const s = stepOf(g, id); const i = into(g, id);
  return s?.kind === 'send' && i.length === 1 && i[0].exit === '' && forth(g).arrows.some((a) => a.from === i[0].from && a !== i[0]);
}
/** Which of the ways out of an ordinary step an arrow is, in their order: `n` of `of`; 0 — a message that only hangs beside the chain. null — an answer has a word of its own, and by the only way the chain itself goes on. */
export function wayOf(g: Graph, a: Arrow): { n: number; of: number } | null {
  if (a.exit) return null; const all = out(g, a.from), main = all.filter((x) => !hangs(g, x.to)), l = main.length ? main : all, n = l.findIndex((x) => keyOf(x) === keyOf(a)) + 1; return n && l.length < 2 ? null : { n, of: l.length };
}
/** Where the ways that come together by these arrows have parted: the nearest step behind all of them; null — there is no one such step. */
export function partedAt(g: Graph, arrows: readonly Arrow[]): string | null {
  const behind = g.steps.map((s) => s.id).filter((id) => arrows.every((a) => reaches(g, id, a.from))), near = behind.filter((id) => !behind.some((x) => x !== id && reaches(g, id, x))); return near.length === 1 ? near[0] : null;
}
export function reaches(g: Graph, from: string, to: string): boolean {
  const seen = new Set([from]); const q = [from], l = forth(g).arrows;
  while (q.length) { const id = q.pop()!; if (id === to) return true; for (const a of l) if (a.from === id && !seen.has(a.to)) { seen.add(a.to); q.push(a.to); } }
  return false;
}

// ---------- circles: an arrow back to a step that stands before. The rules are the service's (shared flow.rs `Graph::new`): what it would refuse is not drawn.
export const ROUNDS = { min: 2, max: 20, first: 5, then: 'ask' } as const;
/** The steps on the ways from the first step of a circle to its last. */
const waysOf = (g: Graph, a: Pick<Arrow, 'from' | 'to'>): Set<string> => new Set(g.steps.map((s) => s.id).filter((id) => reaches(g, a.to, id) && reaches(g, id, a.from)));
const rounds = new WeakMap<Graph, Map<string, Set<string>>>();
/** The circles of a scheme, by the keys of their arrows, each with its steps: those on its ways, and every circle that begins on them and does not end behind it, with all on the ways there — the repair that only leads back
 *  to the tests goes round again in each round of a circle around the tests. (Behind it stands what its last step leads to by the end it goes back by; the other answer of a condition is not behind, it is instead.)
 *  Of two that begin at one step the inner one is that which has nothing the other has not, else that which is left first. (shared flow.rs `Graph::rounds`, word for word: what is refused there is not drawn here) */
function ringsOf(g: Graph): Map<string, Set<string>> {
  const was = rounds.get(g); if (was) return was; type Ids = ReadonlySet<string>; const nth = new Map(g.steps.map((s, i) => [s.id, i])), f = forth(g).arrows, l = backs(g), kind = (id: string) => stepOf(g, id)?.kind, less = (a: Ids, b: Ids) => a.size < b.size && [...a].every((id) => b.has(id));
  // what each takes in of those that begin later on its way
  const all = l.map((a) => {
    const own = waysOf(g, a), on = f.filter((x) => x.from === a.from && x.exit === a.exit); const took = new Set<Arrow>();
    // (each once: one that does not lead back — of a scheme the service would refuse — brings nothing in, and would be found again for ever)
    for (let m; (m = l.find((x) => !took.has(x) && x.to !== a.to && own.has(x.to) && !own.has(x.from) && !on.some((o) => reaches(g, o.to, x.from)))); ) { took.add(m); waysOf(g, { from: m.from, to: a.to }).forEach((id) => own.add(id)); } return { a, own, on };
  });
  // how far one goes along it before all that begin there are left: by a way on, or by an answer nothing follows. (A message beside a step is no way)
  const known = all.map((c) => {
    const here = new Set(all.flatMap((x) => (x.a.to === c.a.to ? [...x.own] : []))), exits = (id: string) => f.filter((x) => x.from === id);
    const ends = [...here].filter((id) => (kind(id) === 'condition' ? exits(id).some((x) => !here.has(x.to)) || (['yes', 'no'] as Exit[]).some((e) => !g.arrows.some((x) => x.from === id && x.exit === e)) : exits(id).some((x) => !here.has(x.to) && kind(x.to) !== 'send')));
    return { ...c, left: new Set([...waysOf(g, c.a)].filter((id) => ends.some((e) => reaches(g, id, e)))) };
  });
  type C = (typeof known)[number]; const before = (x: C, y: C) => x.a.to === y.a.to && (less(x.own, y.own) || (!less(y.own, x.own) && less(x.left, y.left)));
  const out_ = new Map<string, Set<string>>(), done: Arrow[] = []; let rest = known; while (rest.length) {
    const beaten = (x: C) => Number(rest.some((y) => before(y, x))), [x] = [...rest].sort((p, q) => beaten(p) - beaten(q) || p.own.size - q.own.size || nth.get(p.a.from)! - nth.get(q.a.from)! || RANK[p.a.exit] - RANK[q.a.exit]); rest = rest.filter((y) => y !== x);
    const ring = new Set(x.own); for (const m of done) if (m.to === x.a.to && !x.on.some((o) => reaches(g, o.to, m.from))) out_.get(keyOf(m))!.forEach((id) => ring.add(id)); done.push(x.a); out_.set(keyOf(x.a), ring);
  }
  rounds.set(g, out_); return out_;
}
/** The steps a circle is made of; of an arrow that is not there yet — what they would be. */
export function ringOf(g: Graph, a: Arrow): Set<string> { return ringsOf(g).get(keyOf(a)) ?? ringsOf({ ...g, arrows: [...g.arrows, isBack(a) ? a : { ...a, max: ROUNDS.first }] }).get(keyOf(a))!; }
/** Whether an end of a condition in the circle `ring` leads out of it: to some step, and to none of the circle, forward or back. */
const leadsOut = (g: Graph, ring: Set<string>, id: string, exit: Exit): boolean => { const l = g.arrows.filter((a) => a.from === id && a.exit === exit); return stepOf(g, id)?.kind === 'condition' && l.length > 0 && l.every((a) => !ring.has(a.to)); };
/** …and with it the messages that hang on its steps: they go in every round, too. */
export function roundOf(g: Graph, a: Arrow): Set<string> { const ring = ringOf(g, a); return new Set([...ring, ...g.steps.filter((s) => { const l = into(g, s.id); return s.kind === 'send' && l.length > 0 && l.every((x) => ring.has(x.from) && !leadsOut(g, ring, x.from, x.exit)); }).map((s) => s.id)]); }
/** Two circles have nothing in common, or one lies wholly inside the other: whether some two do not. */
function crossed(g: Graph): boolean {
  const l = [...ringsOf(g).values()]; return l.some((a, i) => l.slice(i + 1).some((b) => [...a].some((x) => b.has(x)) && [...a].some((x) => !b.has(x)) === [...b].some((x) => !a.has(x))));
}
/** Why the arrow back `a` cannot stand beside the other ones of `g`; null — it can. */
function ringWhy(g: Graph, a: Arrow): Why | null {
  if (a.from === a.to || !reaches(g, a.to, a.from)) return 'behind'; if (backs(g).some((b) => b.from === a.from && b.exit === a.exit)) return 'again'; return crossed({ ...g, arrows: [...g.arrows, a] }) ? 'cross' : null;
}
/** What stands behind a circle waits for its last step: whether some step would wait for itself so — two circles, each with a way into the other. */
function stuck(g: Graph): boolean {
  const l = forth(g).arrows, waits: [string, string][] = l.map((a) => [a.from, a.to]); for (const b of backs(g)) { const all = roundOf(g, b); for (const a of l) if (all.has(a.from) && !all.has(a.to)) waits.push([b.from, a.to]); }
  let left = g.steps.map((s) => s.id); for (;;) { const now = left, free = now.filter((id) => !waits.some(([f, t]) => t === id && now.includes(f))); if (!free.length) return left.length > 0; left = now.filter((id) => !free.includes(id)); }
}
/** The arrows back that stand no more — a step or an arrow of their circle was taken away — go too; and the number of the format says whether there are any: whoever does not know circles must not run such a scheme otherwise than it is drawn. */
function mend(g: Graph): Graph {
  if (!g.arrows.some(isBack)) return g.v === 2 ? { ...g, v: 1 } : g; let cur = forth(g); const keep = new Set<Arrow>();
  for (const a of backs(g)) { const with_ = { ...cur, arrows: [...cur.arrows, a] }; if (!ringWhy(cur, a) && !stuck(with_)) { cur = with_; keep.add(a); } }
  const v = keep.size ? 2 : 1; return keep.size === backs(g).length ? (g.v === v ? g : { ...g, v }) : { ...g, v, arrows: g.arrows.filter((a) => !isBack(a) || keep.has(a)) };
}
/** Whether an arrow from this end to that step would lead back: it stands before. */
export const goesBack = (g: Graph, from: string, to: string): boolean => from !== to && reaches(g, to, from);
/** the way out of a circle whose rounds are used up — the other end of the one condition that has one, or what stands behind it —: what "go on" needs (shared flow.rs `way_out`) */
export function wayOut(g: Graph, a: Arrow): boolean {
  const ring = ringOf(g, a), ends = [...ring].flatMap((id) => (['yes', 'no'] as Exit[]).filter((e) => leadsOut(g, ring, id, e))); if (ends.length) return ends.length === 1; const all = roundOf(g, a); return forth(g).arrows.some((x) => ring.has(x.from) && !all.has(x.to));
}

export type Why = 'gone' | 'self' | 'start' | 'send' | 'exit' | 'twice' | 'circle' | 'many' | 'behind' | 'again' | 'cross' | 'each';
/** Why an arrow cannot be drawn; null: it can. The order is the order of the words the owner hears. `round` — circles are known where the scheme goes: an arrow to a step that stands before leads back. */
export function refusal(g: Graph, from: string, exit: Exit, to: string, round = true): Why | null {
  const a = stepOf(g, from), b = stepOf(g, to);
  if (!a || !b) return 'gone';
  if (from === to) return 'self';
  if (b.kind === 'start') return 'start';
  if (a.kind === 'send') return 'send';
  if (!exitsOf(a.kind).includes(exit)) return 'exit';
  if (g.arrows.some((x) => keyOf(x) === `${from}|${exit}|${to}`)) return 'twice';
  const back = reaches(g, to, from); if (back && !round) return 'circle';
  if (g.arrows.length >= MAX.arrows) return 'many';
  if (!back && !g.arrows.some(isBack)) return null;
  // (an arrow on may break a circle that is there as well: it would lead into it, or out, where nothing may)
  const it: Arrow = back ? { from, exit, to, max: ROUNDS.first, then: ROUNDS.then } : { from, exit, to }, why = back ? ringWhy(g, it) : null; if (why) return why;
  const next = { ...g, arrows: [...g.arrows, it] }; return crossed(next) ? 'cross' : stuck(next) ? 'each' : null;
}

// ---------- how much an agent decides by itself
/** the service's table: what "ask" and "autonomous" mean at an engine, a word of `wk.checks.*` each */
export type Rights = Record<string, { ask: string; auto: string }>;
/** What an agent has while the owner has not said: "autonomous" where the engine checks each action itself — Claude Code — and where it cannot ask at all, else
 *  "ask". The table is not read yet: by the name of the engine. */
export function modeOf(engine: string, rights: Rights): 'ask' | 'auto' { const r = rights[engine]; return (r ? r.auto === 'auto_mode' || r.ask === 'cannot' : engine === 'claude' || engine === 'antigravity') ? 'auto' : 'ask'; }
/** The owner has chosen the rights of this step himself: another engine leaves them. It is written in the step (`mode_own`, a field of the page's own: the service keeps it and does not read it); and
 *  what is not the word a step of this engine begins with was somebody's choice, too. */
export const ownMode = (s: Step, rights: Rights): boolean => s.mode_own === true || (s.mode !== undefined && s.mode !== modeOf(typeof s.engine === 'string' ? s.engine : '', rights));

// ---------- operations
export type Op =
  | { op: 'add'; step: Step; after?: string }
  | { op: 'del'; id: string }
  | { op: 'set'; id: string; key: string; value: unknown; was?: unknown; guard?: boolean }
  /** `before` — the key of the arrow it stands before in the list, the last one without it: the order of the list is the order of the ways, on the strip and on the canvas */
  | { op: 'link'; arrow: Arrow; before?: string }
  | { op: 'cut'; arrow: Arrow }
  /** the number of an arrow back, and what is done behind it */
  | { op: 'turn'; arrow: Arrow; max: number; then: string }
  | { op: 'place'; at: Record<string, [number, number]> }
  | { op: 'free' };
export interface Lost { why: Why; step: string }
const same = (a: unknown, b: unknown) => JSON.stringify(a ?? null) === JSON.stringify(b ?? null);

/** One operation. It never throws and never half-does; done twice it is done once. `lost`: it cannot be done any more. */
export function apply(g: Graph, op: Op): { graph: Graph; lost?: Lost } {
  switch (op.op) {
    case 'add': {
      if (stepOf(g, op.step.id)) return { graph: g };
      if (g.steps.length >= MAX.steps) return { graph: g, lost: { why: 'many', step: op.step.id } };
      const i = op.after ? g.steps.findIndex((s) => s.id === op.after) : -1; const steps = [...g.steps];
      steps.splice(i < 0 ? steps.length : i + 1, 0, op.step); return { graph: { ...g, steps } };
    }
    case 'del': return stepOf(g, op.id) ? { graph: mend({ ...g, steps: g.steps.filter((s) => s.id !== op.id), arrows: g.arrows.filter((a) => a.from !== op.id && a.to !== op.id) }) } : { graph: g };
    case 'set': {
      const s = stepOf(g, op.id); if (!s) return { graph: g, lost: { why: 'gone', step: op.id } };
      if (same(s[op.key], op.value) || (op.guard && !same(s[op.key], op.was))) return { graph: g };
      const { [op.key]: _old, ...rest } = s; const next = (op.value === undefined ? rest : { ...s, [op.key]: op.value }) as Step;
      return { graph: { ...g, steps: g.steps.map((x) => (x.id === op.id ? next : x)) } };
    }
    case 'link': {
      const why = refusal(g, op.arrow.from, op.arrow.exit, op.arrow.to);
      if (why === 'twice') return { graph: g };
      if (why) return { graph: g, lost: { why, step: op.arrow.to } };
      // (it was drawn on another scheme than this one, by another device: an arrow on that would lead back here, or the other way round, is not the same thing)
      if (isBack(op.arrow) !== reaches(g, op.arrow.to, op.arrow.from)) return { graph: g, lost: { why: 'circle', step: op.arrow.to } }; const i = op.before ? g.arrows.findIndex((a) => keyOf(a) === op.before) : -1; const arrows = [...g.arrows]; arrows.splice(i < 0 ? arrows.length : i, 0, op.arrow); return { graph: mend({ ...g, arrows }) };
    }
    case 'cut': { const k = keyOf(op.arrow); return g.arrows.some((a) => keyOf(a) === k) ? { graph: mend({ ...g, arrows: g.arrows.filter((a) => keyOf(a) !== k) }) } : { graph: g }; }
    case 'turn': {
      const k = keyOf(op.arrow), a = g.arrows.find((x) => keyOf(x) === k); if (!a || !isBack(a)) return { graph: g, lost: { why: 'gone', step: op.arrow.to } }; if (a.max === op.max && a.then === op.then) return { graph: g };
      return { graph: { ...g, arrows: g.arrows.map((x) => (x === a ? { ...a, max: op.max, then: op.then } : x)) } };
    }
    case 'place': return { graph: { ...g, placed: true, steps: g.steps.map((s) => (op.at[s.id] ? { ...s, x: op.at[s.id][0], y: op.at[s.id][1] } : s)) } };
    case 'free': return !g.placed && !g.steps.some((s) => 'x' in s || 'y' in s) ? { graph: g } : { graph: { ...g, placed: false, steps: g.steps.map(({ x: _x, y: _y, ...s }) => s as Step) } };
  }
}
/** Operations one after another, and what takes them back (in the order to be done). */
export function applyAll(g: Graph, ops: readonly Op[]): { graph: Graph; back: Op[]; lost: Lost[] } {
  let cur = g; const back: Op[] = []; const lost: Lost[] = [];
  for (const op of ops) {
    const r = apply(cur, op); if (r.lost) lost.push(r.lost);
    if (r.graph !== cur) back.unshift(...undoOf(cur, op, r.graph));
    cur = r.graph;
  }
  return { graph: cur, back, lost };
}
/** where the arrow of this number stands: before the next one on that stays (`goes` — the arrows that are taken away in the same act; an arrow back may go with any of them) */
const place = (g: Graph, n: number, goes: (a: Arrow) => boolean = () => false): { before?: string } => { const next = g.arrows.slice(n + 1).find((a) => !isBack(a) && !goes(a)); return next ? { before: keyOf(next) } : {}; };
/** the circles that have gone with it, each a link again, behind everything they stand on */
const rings = (g: Graph, now: Graph, but = ''): Op[] => { const left = new Set(now.arrows.map(keyOf)); return backs(g).filter((a) => !left.has(keyOf(a)) && keyOf(a) !== but).map((arrow): Op => ({ op: 'link', arrow, ...place(g, g.arrows.indexOf(arrow)) })); };
function undoOf(g: Graph, op: Op, now: Graph): Op[] {
  switch (op.op) {
    case 'add': return [{ op: 'del', id: op.step.id }];
    case 'del': { const i = g.steps.findIndex((s) => s.id === op.id); return [{ op: 'add', step: g.steps[i], after: g.steps[i - 1]?.id }, ...g.arrows.map((arrow, n) => ({ arrow, n })).filter(({ arrow: a }) => a.from === op.id || a.to === op.id).filter(({ arrow: a }) => !isBack(a)).reverse().map(({ arrow, n }): Op => ({ op: 'link', arrow, ...place(g, n) })), ...rings(g, now)]; }
    // (taken back only while the field still says what this edit put there: what another device wrote since stays)
    case 'set': return [{ op: 'set', id: op.id, key: op.key, value: stepOf(g, op.id)![op.key], was: op.value, guard: true }];
    case 'link': return [{ op: 'cut', arrow: op.arrow }];
    case 'cut': { const n = g.arrows.findIndex((a) => keyOf(a) === keyOf(op.arrow)), a = g.arrows[n]; return isBack(a) ? rings(g, now) : [{ op: 'link', arrow: a, ...place(g, n) }, ...rings(g, now)]; }
    case 'turn': { const a = g.arrows.find((x) => keyOf(x) === keyOf(op.arrow))!; return [{ op: 'turn', arrow: op.arrow, max: a.max!, then: a.then ?? ROUNDS.then }]; }
    case 'place': return g.placed ? [{ op: 'place', at: placesOf(g) }] : [{ op: 'free' }];
    case 'free': return [{ op: 'place', at: placesOf(g) }];
  }
}
/** The same steps and arrows: where the cards stand does not count, nor in what order a field was written (the service writes the fields of a step in its own). */
export function sameScheme(a: Graph, b: Graph): boolean {
  const even = (v: unknown): unknown => (Array.isArray(v) ? v.map(even) : v && typeof v === 'object' ? Object.fromEntries(Object.entries(v).sort(([p], [q]) => (p < q ? -1 : 1)).map(([k, x]) => [k, even(x)])) : v);
  const bare = (g: Graph) => JSON.stringify(even([g.steps.map(({ x: _x, y: _y, ...s }) => s), g.arrows])); return a === b || bare(a) === bare(b);
}
/** What a run takes from a step: its fields but the place, the name and the page's own marks. */
const deedOf = ({ x: _x, y: _y, name: _name, mode_own: _own, name_own: _called, ...s }: Step) => s;
const WORDS: Record<string, readonly string[]> = { agent: ['task'], condition: ['question', 'words'], ask: ['question'], send: ['text'] };
/** What a run that goes by the scheme `ran` has otherwise at a step of the present one: `words` — its task, its question, its text alone; `rest` — its settings;
 *  `none` — the whole step; '' — it does what stands there. ("Start" has done its part when a run begins.) */
export type Aged = '' | 'words' | 'rest' | 'none';
export function agedAt(ran: Graph, now: Graph, id: string): Aged {
  const a = stepOf(ran, id), b = stepOf(now, id); if (!b || b.kind === 'start') return ''; if (!a) return 'none'; const p: Record<string, unknown> = deedOf(a), q: Record<string, unknown> = deedOf(b);
  const other = [...new Set([...Object.keys(p), ...Object.keys(q)])].filter((k) => !same(p[k], q[k])); return !other.length ? '' : other.every((k) => (WORDS[b.kind] ?? []).includes(k)) ? 'words' : 'rest';
}
/** …and whether what the present scheme says beside its steps — what leads where, which steps there are — is another thing than what that run does. */
export function sameWays(ran: Graph, now: Graph): boolean { const l = (g: Graph) => JSON.stringify([g.steps.map((s) => s.id).sort(), g.arrows.map((a) => (isBack(a) ? `${keyOf(a)}|${a.first ?? a.max}|${a.then}` : keyOf(a))).sort()]); return l(ran) === l(now); }
export const placesOf = (g: Graph): Record<string, [number, number]> => Object.fromEntries(g.steps.filter((s) => typeof s.x === 'number' && typeof s.y === 'number').map((s) => [s.id, [s.x!, s.y!]]));

// ---------- what an act of the owner is, as operations
const A = (from: string, exit: Exit, to: string): Arrow => ({ from, to, exit });
/** The end a chain goes on from behind a step of this kind. */
const on = (kind: string): Exit => (kind === 'condition' ? 'yes' : '');
/** The ops of an act, and behind them the circles it has only touched on its way — a step put into a circle, or taken out of it, cuts it for a moment —: each stands again where it still can. An arrow back that the act itself cuts stays cut. */
export function keepRounds(g: Graph, ops: Op[]): Op[] {
  if (!g.arrows.some(isBack)) return ops; const cut = new Set(ops.flatMap((o) => (o.op === 'cut' ? [keyOf(o.arrow)] : []))), next = applyAll(g, ops).graph, there = new Set(next.arrows.map(keyOf)); let cur = next; const more: Op[] = [];
  for (const arrow of backs(g)) { if (there.has(keyOf(arrow)) || cut.has(keyOf(arrow))) continue; const op: Op = { op: 'link', arrow }, r = apply(cur, op); if (r.lost || r.graph === cur) continue; cur = r.graph; more.push(op); }
  return more.length ? [...ops, ...more] : ops;
}
/** the circles an act has taken away without being told to */
export const ringsLost = (g: Graph, ops: readonly Op[]): Arrow[] => { const cut = new Set(ops.flatMap((o) => (o.op === 'cut' ? [keyOf(o.arrow)] : []))), gone = new Set(ops.flatMap((o) => (o.op === 'del' ? [o.id] : []))), there = new Set(applyAll(g, ops).graph.arrows.map(keyOf)); return backs(g).filter((a) => !there.has(keyOf(a)) && !cut.has(keyOf(a)) && !gone.has(a.from) && !gone.has(a.to)); };
/** A new step in the way of `arrows` (all of them lead to one step). A send only hangs on; behind a condition the chain goes on under "yes". Before an arrow back: the new step goes round with the others, and the arrow leaves it — a condition by its "no". */
export function insertOps(arrows: readonly Arrow[], step: Step): Op[] {
  const ops: Op[] = [{ op: 'add', step, after: arrows[0].from }], b = arrows[0];
  if (isBack(b)) return [...ops, { op: 'link', arrow: A(b.from, b.exit, step.id) }, ...(step.kind === 'send' ? [] : [{ op: 'cut', arrow: b } as Op, { op: 'link', arrow: { ...b, from: step.id, exit: step.kind === 'condition' ? 'no' : '' } } as Op])];
  // (each arrow to the new step takes the place of the one it stands for: the way keeps its place among the ways)
  for (const a of arrows) ops.push({ op: 'link', arrow: A(a.from, a.exit, step.id), ...(step.kind === 'send' ? {} : { before: keyOf(a) }) }, ...(step.kind === 'send' ? [] : [{ op: 'cut', arrow: a } as Op]));
  if (step.kind !== 'send') ops.push({ op: 'link', arrow: A(step.id, on(step.kind), arrows[0].to) });
  return ops;
}
/** …behind a step whose end `exit` is open, and one connected with nothing. */
export const behindOps = (from: string, exit: Exit, step: Step): Op[] => [{ op: 'add', step, after: from }, { op: 'link', arrow: A(from, exit, step.id) }];
export const aloneOps = (step: Step): Op[] => [{ op: 'add', step }];
/** A step taken out; its neighbours are joined where that keeps the sense: one way in or one way out, and not both ways of a condition. */
export function removeOps(g: Graph, id: string): Op[] {
  const s = stepOf(g, id); if (!s || s.kind === 'start') return [];
  const ins = into(g, id), outs = out(g, id); const ops: Op[] = [{ op: 'del', id }];
  const split = s.kind === 'condition' && new Set(outs.map((a) => a.exit)).size > 1;
  if (!split && (ins.length === 1 || outs.length === 1)) {
    const have = new Set(g.arrows.map(keyOf));
    // (the joined arrow stands where the one into the step stood)
    for (const i of ins) for (const o of outs) { const a = A(i.from, i.exit, o.to); if (!have.has(keyOf(a))) { have.add(keyOf(a)); ops.push({ op: 'link', arrow: a, ...place(g, g.arrows.indexOf(i), (x) => x.from === id || x.to === id) }); } }
  }
  // (a circle that began or ended here goes on with the neighbour, where there is one)
  for (const b of backs(g)) if (b.from === id || b.to === id) { const to = ins.length === 1 ? ins[0] : null, on_ = outs.length === 1 ? outs[0] : null, a: Arrow | null = b.from === id ? (to && { ...b, from: to.from, exit: to.exit }) : on_ && { ...b, to: on_.to }; if (!a) continue; const now = applyAll(g, ops).graph; if (goesBack(now, a.from, a.to) && !refusal(now, a.from, a.exit, a.to)) ops.push({ op: 'link', arrow: a }); }
  return ops;
}
/** Where "+ Step" puts a step: right behind the step `id` — by its open end, else into its arrow: the first one the chain goes on by, and where nothing but
 *  sendings hangs on it the last of them, so the message stays last. A sending passes nothing on: the place is before it. null — there is none: the ends of a kind
 *  this page does not know are not known, and nothing leads to a loose sending. */
export function behind(g: Graph, id: string): { arrows: Arrow[] } | { from: string; exit: Exit } | null {
  const s = stepOf(g, id); if (!s) return null; if (s.kind === 'send') { const a = into(g, id).at(-1); return a ? { arrows: [a] } : null; } if (!['start', 'agent', 'bot', 'condition', 'ask'].includes(s.kind)) return null;
  // (an answer that leads back has its way already; a step that only leads back is gone on from behind its circle)
  const ways = out(g, id), free = exitsOf(s.kind).find((exit) => !g.arrows.some((a) => a.from === id && a.exit === exit)) ?? (ways.length ? undefined : exitsOf(s.kind)[0]); if (free !== undefined) return { from: id, exit: free };
  return { arrows: [ways.find((a) => stepOf(g, a.to)?.kind !== 'send') ?? ways.at(-1)!] };
}
/** …and with no card chosen: at the end of the chain "Start" begins, by the last way at every fork, before the message it ends with. */
export function atEnd(g: Graph): ReturnType<typeof behind> {
  let id = g.steps.find((s) => s.kind === 'start')?.id; if (!id) return null;
  for (;;) { const on: Arrow | undefined = out(g, id).filter((a) => stepOf(g, a.to)?.kind !== 'send').at(-1); if (!on) return behind(g, id); id = on.to; }
}
/** The one step this one can change places with, or why there is none: the end of a way, a sending — nothing goes on behind it —, a place where ways part or meet. The step's own reason is
 *  said first: a condition stays where it is whatever stands behind it, and a sending whatever stands before it. */
export function swapWith(g: Graph, id: string, to: 'earlier' | 'later'): { a: string; b: string } | 'edge' | 'send' | 'fork' | 'round' {
  const chain = (x: string) => out(g, x).filter((a) => !hangs(g, a.to)); const kind = (x: string) => stepOf(g, x)?.kind ?? '';
  const [b, a] = to === 'earlier' ? [id, into(g, id)[0]?.from] : [chain(id)[0]?.to, id]; if (!a || !b || kind(a) === 'start') return 'edge';
  for (const x of a === id ? [a, b] : [b, a]) { if (kind(x) === 'send') return 'send'; if (!into(g, x).length) return 'edge'; if (kind(x) === 'condition' || into(g, x).length > 1 || chain(x).length > 1) return 'fork'; }
  if (backs(g).some((r) => [r.from, r.to].some((x) => x === a || x === b))) return 'round'; return { a, b };
}
export function swapOps(g: Graph, id: string, to: 'earlier' | 'later'): Op[] {
  const w = swapWith(g, id, to); if (typeof w === 'string') return [];
  const i = into(g, w.a)[0], mid = into(g, w.b)[0], o = out(g, w.b).find((a) => !hangs(g, a.to));
  return [{ op: 'cut', arrow: i }, { op: 'cut', arrow: mid }, ...(o ? [{ op: 'cut', arrow: o } as Op] : []), { op: 'link', arrow: A(i.from, i.exit, w.b), ...place(g, g.arrows.indexOf(i), (x) => x === mid || x === o) }, { op: 'link', arrow: A(w.b, '', w.a) }, ...(o ? [{ op: 'link', arrow: A(w.a, '', o.to) } as Op] : [])];
}
/** A copy: of an agent, a bot or a question right behind it, of a send or a condition beside it. */
export function copyOps(g: Graph, id: string, newId: string): Op[] {
  const s = stepOf(g, id); if (!s || s.kind === 'start') return [];
  // (one agent is asked by one condition: the copy of one that asks looks for words, as a new one there would)
  const { x: _x, y: _y, ...rest } = s; const step = { ...rest, id: newId, ...(s.kind === 'condition' && (!s.by || s.by === 'agent') ? { by: 'words' } : {}) } as Step;
  if (s.kind === 'agent' || s.kind === 'bot' || s.kind === 'ask') { const o = out(g, id).filter((a) => !hangs(g, a.to)); return o.length === 1 ? insertOps(o, step) : behindOps(id, '', step); }
  return [{ op: 'add', step, after: id }, ...into(g, id).map((a): Op => ({ op: 'link', arrow: A(a.from, a.exit, newId) }))];
}

// ---------- a scheme that cannot be drawn as it is (a newer service): drawn as far as it goes, never sent back
/** `odd`: read-only, "Reload the page". Equal ids, arrows to nowhere, to "Start" or out of an end the step does not have, and circles nobody could draw are left out of the picture. */
export function tame(g: Graph): { graph: Graph; odd: boolean } {
  const ids = new Set<string>(); const steps = g.steps.filter((s) => !ids.has(s.id) && !!ids.add(s.id));
  let cur: Graph = { ...g, steps, arrows: [] }; const seen = new Set<string>(); const kind = new Map(steps.map((s) => [s.id, s.kind]));
  // (the ends of a kind this page does not know are not known either: its arrows are drawn as they are)
  const end = (a: Arrow) => kind.get(a.to) !== 'start' && (!['start', 'agent', 'bot', 'condition', 'ask', 'send'].includes(kind.get(a.from)!) || exitsOf(kind.get(a.from)!).includes(a.exit));
  for (const a of [...g.arrows.filter((x) => !isBack(x)), ...backs(g)]) { const k = keyOf(a); if (seen.has(k) || !ids.has(a.from) || !ids.has(a.to) || !end(a) || a.from === a.to || (isBack(a) ? !!ringWhy(cur, a) || stuck({ ...cur, arrows: [...cur.arrows, a] }) : reaches(cur, a.to, a.from))) continue; seen.add(k); cur = { ...cur, arrows: [...cur.arrows, a] }; }
  const odd = ![1, 2].includes(g.v) || (g.v === 1 && g.arrows.some(isBack)) || steps.length !== g.steps.length || cur.arrows.length !== g.arrows.length || steps.filter((s) => s.kind === 'start').length !== 1;
  return { graph: odd ? cur : g, odd };
}
