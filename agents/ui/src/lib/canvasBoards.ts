// The canvas of "Code" has three arrangements of the same cards: "Manual" — the owner's own order and frames, the canvas as it was —,
// and two boards: "By status", a group for what a conversation is doing, and "By workspace", a group a workspace. The canvas is one
// (`ui.cards`): a card taken off it is off all three, one put on it is on all three; a board only says which group a card stands in.
// What is here is pure — no state of the app, types of the API only —, so a check can
// import this file as it is: how the state of a card is read (the one reading behind the dot of a card, state.svelte.ts `dotOf`, and
// the group of "By status"), the groups and their order, the plan of a board.
import type { SessionInfo, PtyInfo } from './api';

/** The arrangements in the order of the switch: by state, by workspace, the owner's own */
export type CanvasBy = 'status' | 'ws' | 'own';
export const CANVAS_BYS: readonly CanvasBy[] = ['status', 'ws', 'own'];
/** What the device kept (`agents.ui` → `canvasBy`): anything but the three is "Manual" — the canvas as it was */
export const canvasBy = (v: unknown): CanvasBy => (v === 'status' || v === 'ws' ? v : 'own');

type Info = SessionInfo | PtyInfo | null | undefined;
/** A bot's conversation asleep (`asleep`): its process was stopped at rest, and the owner's next message starts it by itself
 *  — for the owner it is free, nothing is said of resuming it, and it is not to be stopped. Only with no process: the mark
 *  is taken off by the start. (state.svelte.ts gives it to the app.) */
export const asleep = (i: Info) => !!i && (i as SessionInfo).asleep === true && !i.alive && !(i as SessionInfo).tui;

/** A chat whose turn a restart has cut (`cut_by`): at rest with its process, and its answer does not come — it is among what failed until something is said in
 *  it again */
export const cutOff = (i: Info) => !!i && i.alive && (i as SessionInfo).status === 'idle' && (i as SessionInfo).cut_by === 'restart';

/** What a card's conversation or terminal is doing. Read in the order of the dot: waiting for the owner first, then failed, then
 *  what is in a terminal (a shell, the conversation in its CLI), then the rest; a card with no data (its workspace is not reached) —
 *  `stopped`. A conversation in its CLI does not wait for the owner by agentd's code (the TUI starts after its process is stopped:
 *  agentd main.rs `session_tui`) — if a `waiting` came with one, it would be told as waiting, as its dot is. */
export type Phase = 'waiting' | 'failed' | 'term' | 'asleep' | 'stopped' | 'working' | 'background' | 'starting' | 'ready';
export function phaseOf(kind: 'session' | 'pty', i: Info): Phase {
  if (!i) return 'stopped';
  if (kind === 'pty') return i.alive ? 'term' : 'stopped';
  const s = i as SessionInfo;
  return s.status === 'waiting' ? 'waiting' : s.status === 'error' || cutOff(s) ? 'failed' : s.tui ? 'term' : asleep(s) ? 'asleep' : !s.alive ? 'stopped'
    : s.status === 'working' ? 'working' : s.background ? 'background' : s.status === 'starting' ? 'starting' : 'ready';
}
/** The dot of a phase (app.css `.dot.*`; '' — the grey one) */
export const DOT: Record<Phase, string> = { waiting: 'waiting', failed: 'failed', term: 'ok', asleep: 'ok', stopped: '', working: 'working', background: 'background', starting: 'ok', ready: 'ok' };

/** The groups of "By status", top to bottom. `stopped` ("Stopped") — what is not alive: a conversation with no process, a terminal that
 *  ended, a card with no data (its workspace not reached); the canvas keeps such a card, and it is not to be lost. */
export type Lane = 'waiting' | 'working' | 'background' | 'ready' | 'failed' | 'term' | 'stopped';
export const LANES: readonly Lane[] = ['waiting', 'working', 'background', 'ready', 'failed', 'term', 'stopped'];
/** The group of a phase: one starting works already; a bot's conversation asleep is ready (the owner's message starts it) */
export const LANE: Record<Phase, Lane> = { waiting: 'waiting', working: 'working', starting: 'working', background: 'background', ready: 'ready', asleep: 'ready', failed: 'failed', term: 'term', stopped: 'stopped' };
/** The dot of a group's heading ("In the terminal" has the terminal's glyph instead) */
export const LANE_DOT: Record<Lane, string> = { waiting: 'waiting', working: 'working', background: 'background', ready: 'ok', failed: 'failed', term: 'ok', stopped: '' };
export const laneOf = (kind: 'session' | 'pty', i: Info): Lane => LANE[phaseOf(kind, i)];

export interface Group<T> { id: string; cards: T[] }
/** The plan of a board: which card stands in which group. `cards` — in the owner's order, which stays the order inside a group (it
 *  is changed on "Manual" only); `groupOf` — the group a card stands in now; `ids` — the groups top to bottom (a group not named
 *  there comes after them, in the order of its first card: the workspace of a card the tree does not have); `held` — the cards the
 *  owner works with and the group each is drawn in: kept, a card it does not name takes its own. Every card stands in exactly one
 *  group; an empty group is not in the plan. */
export function plan<T>(cards: readonly T[], keyOf: (c: T) => string, groupOf: (c: T) => string, ids: readonly string[], held?: ReadonlyMap<string, string> | null): Group<T>[] {
  const by = new Map<string, T[]>();
  for (const c of cards) {
    const g = held?.get(keyOf(c)) ?? groupOf(c);
    const list = by.get(g); if (list) list.push(c); else by.set(g, [c]);
  }
  const named = new Set(ids);
  return [...ids.filter(g => by.has(g)), ...[...by.keys()].filter(g => !named.has(g))].map(g => ({ id: g, cards: by.get(g)! }));
}
