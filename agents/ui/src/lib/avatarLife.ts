// Bot avatars come alive now and then: a trick of the whole body — a jump, a somersault, a roll, a dance, a peek, a stretch
// or a character's own — or a small move: a blink, a glance aside, a satellite passing a celestial body. It is to be
// unobtrusive, now and then, not all the time — so the rule is of the whole screen, not of an avatar: one move at a time,
// and the avatars take turns. Ten bots in a list move no more often than one does. The move says a little of the state: a
// bot waiting for the owner gets every second turn and jumps; a bot that has just finished its work somersaults once.
//
// How often and whether at all is the owner's ("Settings → Appearance → Bot avatars", prefs.svelte.ts gives it here by
// `lifeSettings`): from the start of one move to the start of the next — once in 3 to 10 seconds, 6 at first, give or take
// 15 %; the mode — `system`: still when the system asks for less motion, `always`: moving even then, `off`: never moving by
// itself.
//
// A move is an attribute on the avatar (`data-anim`) that the styles of BotAvatar.svelte answer with one run of an
// animation; it is taken off when the move ends. Nothing moves while the page is hidden, for an avatar off the screen, for
// a bot of a stopped workspace (its avatar is not live), or when the mode keeps the avatars still.

import { SETS, type FaceSet } from './bots';

/** The tricks: five every avatar knows (a sprite has no stretch) and a character's own. A tile's own is its former small
 *  move (an antenna, an ear, a tilt …) with a move of the whole face added, an owner's picture's — a breath. */
export type Trick = 'jump' | 'flip' | 'roll' | 'dance' | 'peek' | 'stretch' | 'own';
/** The small moves: blink — the eyes close for a moment; blink2 — twice; glance — the pupils go aside and come back;
 *  pass — the small move of a set that is not a face: a satellite passes over a celestial body, a glint crosses a sign
 *  (neither has eyes), a bubble rises through a sea creature's water. */
export type Small = 'blink' | 'blink2' | 'glance' | 'pass';
export type Move = Trick | Small;
const GENERAL: readonly Trick[] = ['jump', 'flip', 'roll', 'dance', 'peek', 'stretch'];
/** How long a move is on the avatar, ms: a little over its animation; none is longer than 1.7 s. */
const LASTS: Record<Move, number> = { jump: 1160, flip: 1360, roll: 1660, dance: 1460, peek: 1260, stretch: 1260, own: 1660, blink: 320, blink2: 620, glance: 1350, pass: 1450 };
/** The owner's pace: from the start of a move to the start of the next on the screen, s — the range and the first value */
export const EVERY = { min: 3, max: 10, start: 6 } as const;
/** The modes of the moves: as the system says, always, off */
export const MOTIONS = ['system', 'always', 'off'] as const;
export type Motion = (typeof MOTIONS)[number];
/** How far a gap may stray from the pace, either way: the shortest (3 s less 15 %) is still far longer than the longest move,
 *  so no two overlap. */
const SPREAD = 0.15;
/** The quiet before the first move after avatars appear or the page comes back, ms: never longer than the pace. */
const FIRST: [number, number] = [1500, 4000];
/** How often a turn is a trick rather than a small move (0.6; it was 0.55). */
const TRICK = 0.6;
/** How often a trick is the character's own rather than a general one (0.6; it was a half). */
const OWN = 0.6;
/** Below this an avatar is too small for a move to be seen (the 16–18 px ones on a worker's row and in the inbox). */
export const LIVE_MIN_SIZE = 20;

/** What an avatar is drawn as: a set of characters (bots.ts SETS), the owner's picture, or nothing to move (a
 *  placeholder). */
type Kind = FaceSet | 'image';
type Unit = { el: HTMLElement; key: string; seen: boolean };
/** A bot, whatever number of its avatars are on the screen (its line in the list and the head of its chat move as one). */
type Bot = { last: number; trick: Trick | null; state: string; finished: boolean };
const units = new Map<HTMLElement, Unit>();
const bots = new Map<string, Bot>();
let timer: ReturnType<typeof setTimeout> | undefined;
let due = 0;
let lastStart = 0;
/** Every second turn belongs to the bots waiting for the owner, while some are on the screen */
let waitTurn = false;
let watcher: IntersectionObserver | undefined;
let wired = false;
/** The owner's settings as prefs.svelte.ts last gave them (`lifeSettings`) */
let motion: Motion = 'system';
let every: number = EVERY.start;

const rand = ([a, b]: [number, number]) => a + Math.random() * (b - a);
const pick = <T>(xs: readonly T[]): T => xs[Math.floor(Math.random() * xs.length)];
const systemReduced = () => typeof matchMedia === 'function' && matchMedia('(prefers-reduced-motion: reduce)').matches;
/** The system asks for less motion and the owner did not say "always" (the mode follows the system, or the moves are off): not even a
 *  trick asked for is shown — the styles stop it then (BotAvatar.svelte), and the system's wish is above "off" (else the trick would
 *  be put on and not play). */
const reduced = () => motion !== 'always' && systemReduced();
/** Nothing moves by itself: the owner switched the moves off, or the system asks for less motion. */
const still = () => motion === 'off' || reduced();
/** From the start of a move to the start of the next: the owner's pace, give or take 15 % */
const gap = () => every * 1000 * (1 - SPREAD + Math.random() * 2 * SPREAD);
/** The first move after avatars appear: soon, but not later than the pace */
const first = () => Math.min(every * 1000, rand(FIRST));
/** The first move after the page comes back or the system's wish changes: soon and not later than the pace, as after avatars appear,
 *  but not before the pace allows after the last start — a tab hidden for a moment right after a move does not bring the next one
 *  early (it would come in 3 s at a pace of 10 s) */
const again = () => Math.max(first(), Math.min(every * 1000, lastStart + gap() - Date.now()));
const botOf = (key: string): Bot => { let b = bots.get(key); if (!b) bots.set(key, (b = { last: 0, trick: null, state: '', finished: false })); return b; };

function plan(delay: number) {
  if (timer !== undefined) { clearTimeout(timer); timer = undefined; }
  if (!units.size || document.hidden || still()) return;
  due = Date.now() + delay;
  timer = setTimeout(tick, delay);
}

/** The owner's settings (prefs.svelte.ts `apply`: at the start, on a change here and in another tab): a change holds at once.
 *  Off, or the system asking for less motion while the mode follows it — the next move is not planned; on again — it comes
 *  soon; another pace — the next move comes at it, and never later than it was due. */
export function lifeSettings(m: Motion, e: number) {
  if (m === motion && e === every) return;
  motion = m; every = e;
  plan(timer !== undefined ? Math.min(gap(), Math.max(300, due - Date.now())) : first());
}

function kindOf(el: HTMLElement): Kind | null {
  const s = el.dataset.set;
  if (s && s in SETS) return s as FaceSet;
  return el.querySelector('img') ? 'image' : null;
}

/** A trick of a bot: more often its own than a general one; never the same as its last trick. A picture's own move (a
 *  breath) is a small one — a trick is to be plainer to the eye than a blink — so its tricks are the general ones, of
 *  the whole picture. A tile's own trick moves the whole face and is a trick like any other. */
function trickOf(b: Bot, kind: Kind): Trick {
  const g = kind === 'pixel' ? GENERAL.filter(x => x !== 'stretch') : GENERAL;
  const hasOwn = kind !== 'image';
  let m: Trick = hasOwn && Math.random() < OWN ? 'own' : pick(g);
  if (m === b.trick) m = hasOwn && m !== 'own' ? 'own' : pick(g.filter(x => x !== m));
  return m;
}
/** A small move: mostly a blink; a glance now and then by those that have pupils (a cat's and a fox's eyes are arcs); a
 *  sprite blinks once only; a celestial body and a sign have no eyes — a satellite passes the one, a glint crosses the
 *  other; a sea creature now and then lets a bubble rise through its water instead of a blink; a picture has one — a
 *  breath. */
function smallOf(el: HTMLElement, kind: Kind): Small | 'own' {
  if (kind === 'image') return 'own';
  if (kind === 'cosmos' || kind === 'sign') return 'pass';
  const r = Math.random();
  if (kind === 'sea' && r >= 0.75) return 'pass';
  let m: Small = kind === 'pixel' ? (r < 0.75 ? 'blink' : 'glance') : r < 0.55 ? 'blink' : r < 0.68 ? 'blink2' : 'glance';
  if (m === 'glance' && !el.querySelector('.fa-pupils, .k-pup')) m = 'blink';
  return m;
}
/** What a bot does in its turn: a trick a little more often than not, else a small move. */
function choose(b: Bot, el: HTMLElement): Move | null {
  const kind = kindOf(el);
  if (!kind) return null;
  return Math.random() < TRICK ? trickOf(b, kind) : smallOf(el, kind);
}

/** Put a move on an avatar for one run (restarted when it is already on). */
const ends = new WeakMap<HTMLElement, ReturnType<typeof setTimeout>>();
function put(el: HTMLElement, m: Move, side: number) {
  el.style.setProperty('--fa-side', String(side));
  if (el.dataset.anim) { delete el.dataset.anim; void el.getBoundingClientRect(); }
  el.dataset.anim = m;
  clearTimeout(ends.get(el));
  ends.set(el, setTimeout(() => { if (el.dataset.anim === m) delete el.dataset.anim; }, LASTS[m]));
}
function play(key: string, group: Unit[], m: Move | null, now: number) {
  const b = botOf(key);
  b.last = now;
  if (!m) return;
  const kind = kindOf(group[0].el);
  if (m !== 'blink' && m !== 'blink2' && m !== 'glance' && m !== 'pass' && !(m === 'own' && kind === 'image')) b.trick = m;
  lastStart = now;
  const side = Math.random() < 0.5 ? -1 : 1;
  for (const u of group) put(u.el, m === 'glance' && !u.el.querySelector('.fa-pupils, .k-pup') ? 'blink' : m, side);
}

function tick() {
  timer = undefined;
  if (still()) return;
  const now = Date.now();
  // the bots on the screen, each with its avatars there
  const byKey = new Map<string, Unit[]>();
  for (const u of units.values()) {
    if (!u.seen || !u.el.isConnected || botOf(u.key).state === 'stopped') continue;
    byKey.set(u.key, [...(byKey.get(u.key) ?? []), u]);
  }
  // a bot that has just finished goes out of turn: a somersault (a celestial body — its own trick, it has no feet)
  const done = [...byKey.keys()].find(k => botOf(k).finished);
  for (const b of bots.values()) b.finished = false;
  if (done) {
    const g = byKey.get(done)!; const kind = kindOf(g[0].el);
    play(done, g, kind ? (kind === 'cosmos' ? 'own' : 'flip') : null, now);
  } else if (byKey.size) {
    const order = [...byKey.keys()].sort((a, b) => botOf(a).last - botOf(b).last);
    const waiting = order.filter(k => botOf(k).state === 'waiting');
    waitTurn = !waitTurn;
    if (waiting.length && waitTurn) {
      // the one waiting longest without a move jumps
      const k = waiting[0]; const g = byKey.get(k)!;
      play(k, g, kindOf(g[0].el) ? 'jump' : null, now);
    } else {
      // the turn goes to one of those that have been still the longest
      const k = order[Math.floor(Math.random() * Math.ceil(order.length / 2))]; const g = byKey.get(k)!;
      play(k, g, choose(botOf(k), g[0].el), now);
    }
  }
  plan(gap());
}

/** The state of a bot as its avatar is told it. A change from working to quiet — the bot has just finished — earns it a
 *  move out of turn: as soon as the screen's rule allows, not over another move. */
function note(key: string, state: string | null | undefined) {
  const b = botOf(key); const s = state || 'quiet';
  if (b.state === 'working' && s === 'quiet') {
    b.finished = true;
    const at = Math.max(Date.now(), lastStart + every * 1000 * (1 - SPREAD));
    if (timer === undefined || at < due) plan(at - Date.now());
  }
  b.state = s;
}

function wire() {
  if (wired || typeof document === 'undefined') return;
  wired = true;
  document.addEventListener('visibilitychange', () => plan(again()));
  if (typeof matchMedia === 'function') matchMedia('(prefers-reduced-motion: reduce)').addEventListener?.('change', () => plan(again()));
  if (typeof IntersectionObserver === 'function') {
    watcher = new IntersectionObserver((entries) => { for (const e of entries) { const u = units.get(e.target as HTMLElement); if (u) u.seen = e.isIntersecting; } });
  }
}

export type Life = { id: string; state?: string | null } | null | undefined;
/** The action of an avatar that lives: `id` — whose avatar it is (the bot's id), `state` — the bot's state
 *  (`data.botStatus(b).kind`); nothing — the avatar stays still. */
export function avatarLife(node: HTMLElement, life: Life) {
  const set = (l: Life) => {
    const k = l?.id ?? null;
    if (k) note(k, l?.state);
    const had = units.get(node);
    if (had && had.key === k) return;
    if (had) { units.delete(node); watcher?.unobserve(node); delete node.dataset.anim; }
    if (!k) return;
    wire();
    // without an observer every avatar counts as seen
    units.set(node, { el: node, key: k, seen: !watcher });
    watcher?.observe(node);
    if (timer === undefined) plan(first());
  };
  set(life);
  return { update: set, destroy: () => set(null) };
}

/** One run of a character's own trick on an avatar that does not live (the form's gallery: the owner sees what is being
 *  chosen). The owner asked for it: shown with the moves off too, not when the system asks for less motion and the owner did
 *  not say "always". */
export function showTrick(el: Element | null | undefined) {
  const a = el instanceof HTMLElement ? (el.matches('.bot-ava') ? el : el.querySelector<HTMLElement>('.bot-ava')) : null;
  if (!a || reduced()) return;
  put(a, 'own', Math.random() < 0.5 ? -1 : 1);
}
