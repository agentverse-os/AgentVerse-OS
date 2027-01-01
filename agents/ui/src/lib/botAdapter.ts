// What the service saw of the adapter of a workspace (agents botadapter.rs): `adapter` of the workspace's record in the tree
// (`/workspaces`, the hub's snapshot) — the levels its health says of the bots, as the service read them last, and when (`at`); a stopped
// workspace keeps the last seen. Null — the service never saw the adapter: nothing is said of it; a service from before sends no field at
// all. The workspace's word: a level is a small whole number, anything else is 0.
import type { WsProject } from './api';
import { bounded } from './bounds';

export interface Adapter { bot_pause: number; bot_inbox: number; bot_host_limit: number; bot_account: number; bot_progress: number; bot_copies: number;
  /** the bot's requests, its jobs, the outcomes of a turn (`bot_inbox_ends`) and the tool of a report (`bot_reports`), the conversations
   *  the bot opens (`bot_opened`) */
  bot_requests: number; bot_jobs: number; bot_inbox_ends: number; bot_reports: number; bot_opened: number;
  /** a chat, a bot's or any other, goes on with another engine — and with another account of its own, its record along */
  engine_switch: number;
  /** a bot has a place in a room of the bots */
  bot_rooms: number;
  /** when the service saw the adapter last (seconds; after a restart of the service — within the hour); null — not said */
  at: number | null }
const level = (v: unknown): number => (typeof v === 'number' && Number.isInteger(v) && v >= 0 && v <= 1000 ? v : 0);
/** `adapter` of a workspace's record, within bounds; null — the service never saw the adapter, or says nothing of it (one from before) */
export function adapterOf(p: Pick<WsProject, 'adapter'> | null | undefined): Adapter | null {
  const a = p?.adapter;
  if (!a || typeof a !== 'object' || Array.isArray(a)) return null;
  const o = a as Record<string, unknown>;
  return { bot_pause: level(o.bot_pause), bot_inbox: level(o.bot_inbox), bot_host_limit: level(o.bot_host_limit), bot_account: level(o.bot_account), bot_progress: level(o.bot_progress), bot_copies: level(o.bot_copies),
    bot_requests: level(o.bot_requests), bot_jobs: level(o.bot_jobs), bot_inbox_ends: level(o.bot_inbox_ends), bot_reports: level(o.bot_reports), bot_opened: level(o.bot_opened), engine_switch: level(o.engine_switch), bot_rooms: level(o.bot_rooms), at: bounded(o.at, 'time') };
}
/** The chats of the workspace change their engine in place and keep their talk over a change of account; null — not known: the service never saw the adapter, or
 *  is one from before. What the adapter can do with one chat its own `caps.engine_switch` says */
export const keepsTalk = (p: Pick<WsProject, 'adapter'> | null | undefined): boolean | null => { const a = adapterOf(p); return a && a.engine_switch >= 1; };
/** The adapter is a newer one (it sends the workers' progress or the bot's copies): the record of a worker says of its going on itself
 *  — `continues: false`, `waits_for: "day_budget"` —, so what the bot was told of it is not looked at for those */
export const recordSays = (p: Pick<WsProject, 'adapter'> | null | undefined): boolean => { const a = adapterOf(p); return !!a && (a.bot_progress >= 1 || a.bot_copies >= 1); };
