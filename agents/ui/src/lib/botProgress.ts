// Where a bot's workers stand: `workers_progress` of "bot context" — up to eight of the bot's workers, those at work first, each
// with what the platform read in its own journal: its plan (the steps around the current one, how many are done of how many), its
// last line, its tool calls in the turn, when the turn began and ended. No field — an agent from before: nothing is drawn. The
// service checks the field on its way; one from before passes it as the agent sent it, so the app reads it within bounds itself:
// a plain id, each worker once, every text one line within its limit, every number a safe integer, a time one that can be true, a
// plan of one to twelve steps in one of three states with counts that agree with the steps shown — or no plan. The steps and the
// last line are the worker's own words: they are said as text, in quotes, as its words.
import { plainId } from './api';
import { bounded } from './bounds';
import { oneLine } from './botWorkers';

export type StepState = 'pending' | 'in_progress' | 'completed';
const STATES: readonly string[] = ['pending', 'in_progress', 'completed'];
export interface PlanStep { step: string; status: StepState }
/** The plan as far as it is shown: its steps around the current one, where the first of them stands in the whole plan, how many
 *  of the whole are done of how many; `partial` — the counts are a part's (`plan_partial`: tasks were made where the journal was
 *  not read) */
export interface Plan { steps: PlanStep[]; from: number; done: number; total: number; partial: boolean }
/** One worker's progress as the app reads it. `plan` null and `unread` — the plan is not in the part of the journal read (it is
 *  not known whether the engine gave one); `plan` null, not `unread` — the engine has given none. `since` — the calls are counted
 *  from then (seconds): the journal was read from its tail. `open` — its turn goes on (a live worker's only); `cut` — the journal
 *  has a turn open and the process is gone (it went with the adapter). Times — seconds */
export interface WorkerProgress {
  worker: string; plan: Plan | null; unread: boolean; last: string | null;
  callsTurn: number | null; callsTotal: number | null; since: number | null;
  turnAt: number | null; open: boolean; turnEnd: number | null; cut: boolean;
  /** the adapter says the turn was open at the first event of the journal's tail it read: its start and the calls before are not read —
   *  `turnAt` is that first event, `callsTurn` the tail's alone. Only with a `turnAt`; an adapter from before says nothing, and the same
   *  is told from the times (`sinceTail`) */
  fromTail: boolean;
}
/** A step one line of at most 120 characters and the ellipsis of one cut; the last line — 200 */
const STEP_MAX = 121;
const LINE_MAX = 201;
const PLAN_MAX = 12;
/** The contract's eight; a list longer is the workspace's word too — the rest is left out */
const LIST_MAX = 8;

function planOf(r: Record<string, any>): Plan | null {
  const raw = r.plan;
  if (!Array.isArray(raw) || !raw.length || raw.length > PLAN_MAX) return null;
  const steps: PlanStep[] = [];
  for (const s of raw) {
    const step = s && typeof s === 'object' ? oneLine((s as Record<string, unknown>).step, STEP_MAX) : '';
    const status = s && typeof s === 'object' ? (s as Record<string, unknown>).status : null;
    if (!step || typeof status !== 'string' || !STATES.includes(status)) return null;
    steps.push({ step, status: status as StepState });
  }
  const from = bounded(r.plan_from, 'count'); const done = bounded(r.plan_done, 'count'); const total = bounded(r.plan_total, 'count');
  if (from == null || done == null || total == null || done > total || from + steps.length > total) return null;
  // (counts that agree with the steps shown: as many done at least as are shown done, as many left as are shown not done)
  const shownDone = steps.filter(s => s.status === 'completed').length;
  if (done < shownDone || total - done < steps.length - shownDone) return null;
  return { steps, from, done, total, partial: r.plan_partial === true };
}
/** One entry of `workers_progress`, within bounds; null — not one (no plain id, not an object) */
export function progressOf(v: unknown): WorkerProgress | null {
  if (!v || typeof v !== 'object' || Array.isArray(v)) return null;
  const r = v as Record<string, any>;
  if (!plainId(r.worker)) return null;
  const plan = planOf(r);
  const open = r.turn_open === true;
  return {
    worker: r.worker, plan, unread: !plan && r.plan_unread === true, last: oneLine(r.last_line, LINE_MAX) || null,
    callsTurn: bounded(r.calls_turn, 'count'), callsTotal: bounded(r.calls_total, 'count'), since: bounded(r.calls_since, 'time'),
    turnAt: bounded(r.turn_at, 'time'), open, turnEnd: open ? null : bounded(r.turn_end, 'time'), cut: !open && r.turn_cut === true,
    fromTail: r.turn_from_tail === true && bounded(r.turn_at, 'time') != null,
  };
}
/** `workers_progress` of the context: each worker once (the first entry stays), eight at most; null — no field (an agent from
 *  before), or one of no known shape */
export function workersProgress(v: unknown): WorkerProgress[] | null {
  if (!Array.isArray(v)) return null;
  const out: WorkerProgress[] = []; const seen = new Set<string>();
  for (const x of v) {
    const p = progressOf(x);
    if (!p || seen.has(p.worker)) continue;
    seen.add(p.worker); out.push(p);
    if (out.length === LIST_MAX) break;
  }
  return out;
}
/** The step to name: the one in progress (`now`), else the next one not begun (`next`); none — every step shown is done */
export function stepOf(plan: Plan): { word: 'now' | 'next'; text: string } | null {
  const now = plan.steps.find(s => s.status === 'in_progress');
  if (now) return { word: 'now', text: now.step };
  const next = plan.steps.find(s => s.status === 'pending');
  return next ? { word: 'next', text: next.step } : null;
}
/** Whether the calls of the turn are counted from the journal's tail, not from the turn's start: the journal was read from its
 *  tail (`since` — the time of the first event read) and the turn the adapter knows began no later than that (agentd
 *  botprogress.rs: a tail that begins in the middle of a turn opens it at its first event), or its start is not known. A turn
 *  that began later in the tail is counted whole */
export const sinceTail = (p: WorkerProgress): boolean => p.since != null && (p.turnAt == null || p.turnAt <= p.since);
/** The signature of a bot's workers as the tree has them: what changes when one of them writes to its journal (`last_seq`),
 *  changes its state or its process comes or goes — when where they stand may have changed */
/** A moment of the adapter's clock as the contract sends it (ms) — `at` of a hub's frame of where the workers stand, `now.at` of the bot's
 *  context —, in ms, when it can be true (bounds.ts); null — not said, or not one that can be true. Only to tell which of the two is newer
 * : never against the service's or this device's clock */
export const adapterMs = (v: unknown): number | null => (typeof v === 'number' && bounded(v, 'time') != null ? Math.floor(v > 1e11 ? v : v * 1000) : null);
export const workersSig = (list: readonly { id: string; status: string; alive: boolean; last_seq?: number }[]): string =>
  list.map(w => `${w.id}:${w.status}:${w.alive ? 1 : 0}:${w.last_seq ?? 0}`).join(',');
/** The states of the workers of a signature — without what each has written (`last_seq`): what changes when one starts, ends its turn,
 *  waits for the owner, or its process comes or goes */
export const statesOf = (sig: string): string => sig.replace(/:\d+(?=,|$)/g, '');
/** The workers of a signature that are at work — their process runs, in a turn or starting —, each with what it has written: what
 *  changes when one of them writes on; '' — none is at work */
export const atWorkOf = (sig: string): string => sig.split(',').filter(x => /:(?:working|starting):1:\d+$/.test(x)).join(',');
