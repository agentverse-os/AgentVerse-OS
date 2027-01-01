// The words of the work beside a conversation: what subagents.ts counted, said in the app's language. One place, so the feed, a
// subagent's own feed, the shelf and the tree say the same thing the same way.
import { t, tn } from './i18n';
import { clock, runKinds, span, tok, type GroupSum, type RunKind, type Sub, type WorkState } from './subagents';

export const stateWord = (s: WorkState): string => t(`sa.s.${s}`);
/** A time that is over: "42 s", "1 min 8 s", "2 h 5 min". */
export function durWords(ms: number): string {
  const { h, m, s } = span(ms);
  return h ? (m ? t('dur.hm', { h, m }) : t('dur.h', { h })) : m ? (s ? t('dur.ms', { m, s }) : t('dur.m', { m })) : t('dur.s', { s });
}
/** How long: a running clock while it works, the time it took once it is over, nothing when its end is not known. */
export const timeOf = (x: { state: WorkState; startTs: number; ms: number | null }, now: number): string => (x.state === 'working' ? clock(now - x.startTs) : x.ms != null ? durWords(x.ms) : '');
/** The verdict of a group, part by part: "1 is working · 1 done · 1 failed"; all done — one word. What went wrong is said at
once. */
export function verdict(g: GroupSum): { state: WorkState | 'all'; text: string }[] {
  if (g.allDone) return [{ state: 'all', text: t('sa.allDone') }];
  return (['working', 'done', 'failed', 'lost', 'stopped'] as WorkState[]).filter(s => g.counts[s] > 0).map(s => ({ state: s, text: tn(`sa.c.${s}`, g.counts[s]) }));
}
/** The time and the tokens of a group, as its line ends. */
export function groupStat(g: GroupSum, now: number): string {
  const time = g.since != null ? clock(now - g.since) : g.ms != null ? durWords(g.ms) : '';
  return [time, g.tokens != null ? tok(g.tokens) : ''].filter(Boolean).join(' · ');
}
/** What a subagent is at, in one line: what it does, why it fell, what it brought. */
export function nowLine(s: Sub): { text: string; tone: '' | 'bad' | 'wait' } {
  if (s.state === 'working') return { text: s.now, tone: '' };
  if (s.state === 'failed') return { text: oneLine(s.result) || t('sa.s.failed'), tone: 'bad' };
  if (s.state === 'stopped') return { text: t('sa.stoppedLine'), tone: '' };
  if (s.state === 'lost') return { text: t('sa.lostLine'), tone: 'wait' };
  return { text: oneLine(s.result), tone: '' };
}
export function oneLine(s: string, max = 200): string { const l = s.trim().split('\n').find(x => x.trim()) ?? ''; const c = [...l.trim()]; return c.length > max ? `${c.slice(0, max).join('')}…` : c.join(''); }
/** "general-purpose · claude-fable-5-2 · 14.1k tokens · 9 steps" — what is known, nothing else. */
export function facts(s: Sub): string {
  return [s.kind, s.model, s.tokens != null ? t('sa.tokens', { n: tok(s.tokens) }) : '', s.tools ? tn('sa.steps', s.tools) : ''].filter(Boolean).join(' · ');
}
const NOUN: Record<RunKind, string> = { read: 'file', edit: 'file', search: 'time', cmd: 'cmd', tool: 'tool' };
/** A run in words — what kind of work it was, in the order it was first done: "Read 3 files, searched 2 times and ran a command".
 *  One of a kind goes without its number; while the run goes the same words stand in the present tense, so the line changes in its
 *  place when the run is over. */
export function runWords(calls: { name: string; input: any }[], live: boolean): string {
  const parts = runKinds(calls).map(({ kind, n }, i) => {
    const verb = t(`run.v.${kind}.${live ? 'live' : 'done'}`);
    const v = i ? verb.charAt(0).toLocaleLowerCase() + verb.slice(1) : verb;
    const noun = n === 1 ? t(`run.n.${NOUN[kind]}.x1`) : tn(`run.n.${NOUN[kind]}`, n);
    return noun ? `${v} ${noun}` : v;
  });
  return parts.length < 2 ? parts.join('') : `${parts.slice(0, -1).join(t('run.sep'))}${t('run.and')}${parts[parts.length - 1]}`;
}
