// The jobs of a bot — what of them the main chunk has: the line of a bot in the list (how many, how soon), the levels of a workspace's agent,
// whether "Work" shows the block "Jobs", the routes of the signing of a routine's webhook. The block itself — BotJobs.svelte with its card, its form
// and its store (jobsState.svelte.ts), the routes and the words of the jobs (botJobs.ts, i18n/lazy/jobs.ts) — is a chunk of its own, loaded the
// first time "Work" shows a bot that has the jobs (the size of the main chunk); the main chunk keeps the words of the line of a bot, of the tab
// "Jobs", of the signing and of the reports (i18n/messages/jobs.ts).
import type { Component } from 'svelte';
import { own, type Bot, type WsProject } from './api';
import { t, tn } from './i18n';

const MS_MIN = 1_577_836_800_000;
/** a moment the service sent (ms), when it can be true: from 2020 to 400 days from now by this device's clock (a term is up to 366 days) */
export const msOf = (v: unknown): number | null => (typeof v === 'number' && Number.isSafeInteger(v) && v >= MS_MIN && v <= Date.now() + 400 * 86_400_000 ? v : null);
const count = (v: unknown): number | null => (typeof v === 'number' && Number.isSafeInteger(v) && v >= 0 ? v : null);

/** `jobs: {count, next}` of the bot's record in the list (botjobs.rs `summary`): how many it has, when the next runs (ms); null — none or not said */
export function summaryOf(b: Bot): { count: number; next: number | null } | null {
  const j = (b as unknown as { jobs?: unknown }).jobs;
  if (!j || typeof j !== 'object') return null; const o = j as Record<string, unknown>;
  const n = count(o.count); return n ? { count: Math.min(n, 999), next: msOf(o.next) } : null;
}
/** A level of the workspace's adapter (botAdapter.ts reads the levels of before; these are of the jobs): a small whole number, anything else
 *  0; null — the service never saw the adapter, or says nothing of it */
export function levelOf(p: Pick<WsProject, 'adapter'> | null | undefined, key: 'bot_jobs' | 'bot_inbox_ends' | 'bot_reports'): number | null {
  const a = p?.adapter; if (!a || typeof a !== 'object' || Array.isArray(a)) return null;
  const v = (a as Record<string, unknown>)[key]; return typeof v === 'number' && Number.isInteger(v) && v >= 0 && v <= 1000 ? v : 0;
}
/** "Work" shows the block "Jobs": a service that names `bot_jobs` (`knows`), a workspace whose agent knows the runs of the jobs or is not known yet
 *  (`level` of `bot_jobs`: the block is not hidden for an adapter the service never saw) */
export const jobsOn = (knows: boolean | null, level: number | null): boolean => knows === true && (level == null || level >= 1);
/** How soon, with no zone (the line of a bot in the list: its record says when, not on whose clock): "in 2 h", "in 3 d" */
export function soonWords(at: number, now = Date.now()): string {
  const d = at - now;
  if (d < 60_000) return t('bj.next.now');
  if (d < 3_600_000) return t('bj.next.min', { n: Math.round(d / 60_000) });
  if (d < 86_400_000) return t('bj.next.h', { h: Math.round(d / 3_600_000) });
  return t('bj.next.d', { n: Math.round(d / 86_400_000) });
}
/** "3 jobs" — the count of a bot's jobs */
export const jobsCount = (n: number) => tn('bj.count', n);
/** The signing of a routine's webhook (routines.rs `routine_signing`, `routine_unsigning`) */
export const signingApi = {
  /** a new signing key in place of the one before — `{routine, signing_key}`, the key shown once */
  sign: (routine: string) => own<unknown>('POST', `/routines/${encodeURIComponent(routine)}/signing`, {}),
  /** …and its webhook unsigned again: the record */
  unsign: (routine: string) => own<unknown>('DELETE', `/routines/${encodeURIComponent(routine)}/signing`),
};

let block: Promise<Component<{ bot: Bot }>> | null = null;
/** The block "Jobs" — its chunk, asked once (its words come with it: botJobs.ts adds them to the dictionaries before the block draws); a chunk
 *  that did not come is asked again the next time "Work" shows the block */
export function loadJobsBlock(): Promise<Component<{ bot: Bot }>> {
  return (block ??= import('./BotJobs.svelte').then((m) => m.default, (e: unknown) => { block = null; throw e; }));
}
