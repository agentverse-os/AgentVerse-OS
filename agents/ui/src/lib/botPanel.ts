// What the blocks of the bot panel (BotSide.svelte) share: the colour of each source of the start text (the bar of its
// block and its margin in "Show it whole" are the same colour), dates in the panel's words, a worker's state, a plain line
// diff for "before / after".
import { t, tn, fmt } from './i18n';
import { PALETTE } from './bots';
import type { SessionInfo } from './api';
import { cutOff } from './canvasBoards';
import type { SourceKey } from './botContext';

/** The colour of a source: the avatar palette for what AgentVerse OS composes, a grey for what the engine brings */
export const SRC_COLOR: Record<SourceKey | 'hidden', string> = {
  identity: PALETTE.blue.to, soul: PALETTE.violet.to, owner: PALETTE.pink.to, memory: PALETTE.green.to, rules: PALETTE.amber.to,
  abilities: PALETTE.cyan.to, project: 'var(--fg-3)', servers: 'var(--line-3)', diary: PALETTE.green.from, conversations: PALETTE.cyan.from, items: PALETTE.amber.from, recap: PALETTE.blue.from, rooms: PALETTE.pink.from, voice: PALETTE.violet.from, hidden: 'var(--line-2)',
};
/** The colour of a piece of the start text by its key; a key the panel does not know is grey */
export const srcColor = (k: string) => (SRC_COLOR as Record<string, string>)[k] ?? 'var(--line-3)';

const sameDay = (a: Date, b: Date) => a.toDateString() === b.toDateString();
/** "today 15:10", "yesterday 21:40", "27.11 09:12" — unix seconds */
export function stamp(ts: number): string {
  const d = new Date(ts * 1000); const now = new Date(); const y = new Date(now.getTime() - 86400e3);
  const hm = fmt.time(d);
  if (sameDay(d, now)) return `${t('bp.chron.today').toLowerCase()} ${hm}`;
  if (sameDay(d, y)) return `${t('bp.chron.yesterday').toLowerCase()} ${hm}`;
  return `${fmt.date(d, { day: '2-digit', month: '2-digit' })} ${hm}`;
}
/** "29.11 14:02" */
export const dayTime = (ts: number) => `${fmt.date(ts * 1000, { day: '2-digit', month: '2-digit' })} ${fmt.time(ts * 1000)}`;
export const hm = (ts: number) => fmt.time(ts * 1000);
/** A day's heading in the chronicle: "Today · 29 November", "Yesterday · 28 November", "27 November" */
export function dayHead(ts: number): string {
  const d = new Date(ts * 1000); const now = new Date(); const long = fmt.date(d, { day: 'numeric', month: 'long' });
  if (sameDay(d, now)) return `${t('bp.chron.today')} · ${long}`;
  if (sameDay(d, new Date(now.getTime() - 86400e3))) return `${t('bp.chron.yesterday')} · ${long}`;
  return long;
}
export const dayKey = (ts: number) => new Date(ts * 1000).toDateString();
export const chars = (n: number) => n.toLocaleString();

/** "29.11" of "2026-11-29" */
export const dayShort = (day: string) => `${day.slice(8, 10)}.${day.slice(5, 7)}`;
/** What a write before compaction put down: "+2 to memory, 1 note", only the parts there are; nothing — null, and
 *  the caller says so in its own words */
export function flushNums(added: number, notes: number): string | null {
  const parts = [added ? t('bp.flushAdded', { n: added }) : '', notes ? tn('bp.notes', notes) : ''].filter(Boolean);
  return parts.length ? parts.join(', ') : null;
}
/** A sentence with a link in it: the text before and after `{title}` */
export function around(key: string, params: Record<string, unknown>): [string, string] {
  const s = t(key, { ...params, title: '\u0000' });
  const i = s.indexOf('\u0000');
  return i < 0 ? [s, ''] : [s.slice(0, i), s.slice(i + 1)];
}

/** A worker's state as the panel words it: at work, waiting for a decision, stopped, failed */
export type WorkerState = 'working' | 'waiting' | 'stopped' | 'failed';
export const workerState = (w: SessionInfo): WorkerState =>
  w.status === 'waiting' ? 'waiting' : w.status === 'error' || cutOff(w) ? 'failed' : w.alive && (w.status === 'working' || w.status === 'starting') ? 'working' : 'stopped';

/** A memory entry the sleep made only from workers' or the system's diary lines: `2026-11-30: (worker) text`. The panel
 *  shows the marker as a chip; the editor keeps the file's own text. */
export function workerEntry(line: string): { head: string; rest: string } | null {
  const m = /^(\d{4}-\d\d-\d\d: )\(worker\) ([\s\S]*)$/.exec(line);
  return m ? { head: m[1], rest: m[2] } : null;
}
/** A line without the marker, and whether it had one */
export const unmark = (line: string): [string, boolean] => { const w = workerEntry(line); return w ? [w.head + w.rest, true] : [line, false]; };
/** A plain line diff: each line of `before` and `after` with whether it stays, goes or comes (longest common subsequence) */
export function lineDiff(before: string, after: string): { was: { text: string; gone: boolean }[]; now: { text: string; added: boolean }[] } {
  const a = before.replace(/\n$/, '').split('\n'), b = after.replace(/\n$/, '').split('\n');
  const n = a.length, m = b.length;
  const L = Array.from({ length: n + 1 }, () => new Array<number>(m + 1).fill(0));
  for (let i = n - 1; i >= 0; i--) for (let j = m - 1; j >= 0; j--) L[i][j] = a[i] === b[j] ? L[i + 1][j + 1] + 1 : Math.max(L[i + 1][j], L[i][j + 1]);
  const keepA = new Set<number>(), keepB = new Set<number>();
  for (let i = 0, j = 0; i < n && j < m;) { if (a[i] === b[j]) { keepA.add(i); keepB.add(j); i++; j++; } else if (L[i + 1][j] >= L[i][j + 1]) i++; else j++; }
  return { was: a.map((text, i) => ({ text, gone: !keepA.has(i) })), now: b.map((text, j) => ({ text, added: !keepB.has(j) })) };
}
