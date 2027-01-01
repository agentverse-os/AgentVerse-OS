// The change of a chat's engine: what the record and the journal of a chat say of it, and what the record of a bot says of its main chat. The first two are
// the workspace's word: an engine this app does not have, an id that is not plain are no change. Nothing here says which engine or mode a chat may go to —
// that is the adapter's to judge, and its refusal is shown in its own words.
import { ADAPTERS } from './adapters';
import type { BotBody, Engine, SessionEvent, SessionInfo } from './api';
import { plainId } from './api';
import { oneLine, workerOf } from './botWorkers';
import { engineTitle } from './state.svelte';
import { t } from './i18n';
type Obj = Record<string, unknown>;
const obj = (v: unknown): Obj | null => (v && typeof v === 'object' && !Array.isArray(v) ? (v as Obj) : null);
const str = (v: unknown, max = 200) => (typeof v === 'string' && v ? v.slice(0, max) : null);
const num = (v: unknown) => (typeof v === 'number' && Number.isSafeInteger(v) && v > 0 ? v : 0);
const engine = (v: unknown): v is string => typeof v === 'string' && Object.hasOwn(ADAPTERS, v);

// ---- the chat's record
/** The engine the chat has just left, while a return to it costs no retelling. `account` as the record has it: '' — the gate the owner chose, null — none was
 *  chosen: the two are not the same to the service of the bots */
export interface EngineLeft { agent: string; model: string | null; account: string | null }
/** The owner's choice of another engine that waits for the chat's next message; `account`: null — the project's gate; `waits` — what comes before the move
 *  besides a message; `at` — when it was made (ms) */
export interface EngineNext { agent: string; model: string | null; account: string | null; effort: string | null; back: boolean; waits: 'turn' | 'request' | 'tasks' | 'terminal' | 'call' | null; tasks: number; at: number }
export function engineLeftOf(s: Pick<SessionInfo, 'engine_left'> | null | undefined): EngineLeft | null {
  const o = obj(s?.engine_left); return o && engine(o.agent) ? { agent: o.agent, model: str(o.model), account: plainId(o.account) || o.account === '' ? (o.account as string) : null } : null;
}
const WAITS: readonly unknown[] = ['turn', 'request', 'tasks', 'terminal', 'call'];
export function engineNextOf(s: Pick<SessionInfo, 'engine_next'> | null | undefined): EngineNext | null {
  const o = obj(s?.engine_next); if (!o || !engine(o.agent)) return null;
  return { agent: o.agent, model: str(o.model), account: plainId(o.account) ? o.account : null, effort: str(o.effort, 40), back: o.back === true, waits: WAITS.includes(o.waits) ? (o.waits as EngineNext['waits']) : null, tasks: num(o.tasks), at: num(o.at) };
}

// ---- the chat's feed
export interface Moved { seq: number; ts: number; from: { agent: string; model: string | null }; to: { agent: string; model: string | null }; mode: string | null; only: boolean; stopped: number }
/** the divider of the feed: the chat went from one engine to another; null — any other event */
export function movedOf(e: SessionEvent): Moved | null {
  if (e.kind !== 'system' || e.subtype !== 'engine_switched') return null;
  const d = obj(e.data) ?? {}; const side = (v: unknown) => { const o = obj(v); return o && typeof o.agent === 'string' && o.agent ? { agent: o.agent.slice(0, 40), model: str(o.model) } : null; };
  const from = side(d.from), to = side(d.to); if (!from || !to) return null;
  return { seq: e.seq, ts: num(e.ts), from, to, mode: str(obj(d.mode)?.to, 60), only: d.scope === 'chat', stopped: num(d.stopped_tasks) };
}
/** The engine an event of the feed is of. The feed loaded is always a whole tail of the journal, so a change after the event is in it as well: the engine is the
 *  one the next change left. After the last one — the engine it went to: the record says so too, but it is read a moment later than the divider comes (and not
 *  at all without a network). No change in what is loaded — the record's, `now`: were there one further back, all that is loaded stands after it */
export const engineAt = (moves: readonly Moved[], seq: number, now: string | undefined): string | undefined => moves.find(m => m.seq > seq)?.from.agent ?? moves.at(-1)?.to.agent ?? now;
/** "Codex was given a summary of the chat: 21,400 characters of 36,000" — of an engine that lost its own conversation too; null — any other event, and an
 * older one (it has the words alone). `part` — only what was written without it, at a return */
export function recapOf(e: SessionEvent): { agent: string; chars: number; max: number; part: boolean } | null {
  if (e.kind !== 'system' || e.subtype !== 'recap_sent') return null;
  const d = obj(e.data); const chars = num(d?.chars), max = num(d?.max);
  return d && chars && max && typeof d.agent === 'string' ? { agent: d.agent.slice(0, 40), chars, max, part: d.why === 'back' } : null;
}

// ---- a bot's record
/** What came of a bot's new engine for its main chat (`engine_switch` of the edit's answer and of the bot's record, agents botaccount.rs `EngineSwitch`).
 *  `back` — the edit that takes it back: of what the chat is on (`from`) the fields the change has changed — a field the owner has changed since is his.
 *  `note` — the service's own words, Russian alone. Null — none, or of no known shape */
export interface EngineSwitch { chat: string | null; from: string; to: string; state: string; waits: string | null; why: string; note: string; back: BotBody; at: number }
const STATES: readonly unknown[] = ['message', 'now', 'pending', 'waits', 'again', 'refused', 'none'];
const WAY = ['agent', 'model', 'effort', 'account', 'mode', 'worker_model', 'worker_effort'] as const;
export function engineSwitchOf(v: unknown): EngineSwitch | null {
  const o = obj(v), from = obj(o?.from), to = obj(o?.to);
  if (!o || !from || !to || !engine(from.agent) || !engine(to.agent) || !STATES.includes(o.state)) return null;
  const back = Object.fromEntries(WAY.filter(k => typeof from[k] === 'string' && (k === 'agent' || from[k] !== to[k])).map(k => [k, from[k]])) as BotBody;
  return { chat: plainId(o.chat) ? o.chat : null, from: from.agent, to: to.agent, state: o.state as string, waits: str(o.waits, 40), why: oneLine(o.why, 400), note: oneLine(o.note, 600), back, at: num(o.at) };
}
/** the change has not come to the main chat yet, or was refused by it: said until it is over (`message` is said by the chat's own record) */
export const switchOpen = (s: EngineSwitch): boolean => ['pending', 'waits', 'again', 'refused'].includes(s.state);
/** What stands between a bot with hands and its workspace on engine `to`, when it is not what stands there on `from`; '' — the same, or not known. The bot itself
 *  is checked as its workers are "on their own" (agentd bots.rs `full_mode`: Codex and Antigravity ask nothing, pi never does) — but on Claude Code, where its
 *  chat comes in the mode that asks (`engine_mode`) */
export function botEngineWarn(catalog: Engine[] | undefined, from: string, to: string): string {
  const checks = (id: string) => workerOf(catalog, id)?.modes[id === 'claude' ? 'default' : 'auto']?.checks ?? null; const now = checks(to);
  return now && now !== checks(from) ? t('wk.f.on', { engine: engineTitle(to), what: t(`wk.checks.${now}`) }) : '';
}
