// What an open room says: a note of the feed, a line at work, a day, the money of a request — each from the codes of the service, in the owner's words. A code
// this build does not know is said by the service's own words, never by the code. The words of the room come with this module, before anything is drawn.
import { addMessages, fmt, t, tn } from '../i18n';
import words from '../i18n/lazy/rooms';
import editWords from '../i18n/lazy/roomsEdit';
import fileWords from '../i18n/lazy/roomsFiles';
import jobWords from '../i18n/lazy/roomsJobs';
import { data, money, whenWords } from '../state.svelte';
import { clock } from '../talks';
import { oneLine } from '../flowsLite';
import type { NoteLine, RoomReq, RoomTurn } from '../roomsLite';
for (const w of [words, editWords, jobWords, fileWords]) addMessages(w);

/** a sentence that ends with somebody else's words; without them it ends before them. (The service's own words begin small, for they stand behind a colon elsewhere: behind a full stop they are a sentence) */
function withWords(key: string, bot: string, said: string): string {
  const [before, after = ''] = t(key, { bot, words: '\u0001' }).split('\u0001'), w = oneLine(said, 300); if (!w) return before.replace(/[\s:.]+$/, '');
  return before + (/\.\s*$/.test(before) && /^\p{Ll}/u.test(w) ? w[0].toUpperCase() + w.slice(1) : w) + after;
}
const NO: Record<string, string> = { provider: 'provider', provider_limit: 'providerLimit', paused: 'paused', stop_all: 'paused', budget: 'budget', spending: 'spending', adapter: 'adapter', empty: 'empty', unknown: 'unknown', closed: 'closed', expired: 'expired' };
/** `lead` — the name of him who leads now, when he who has gone led (`out`). The divider `anew` and the note `job` are components of their own (RoomAnew, RoomRun) */
export function noteWords(l: Pick<NoteLine, 'code' | 'why' | 'words' | 'until' | 'bot' | 'text' | 'off'>, bot: string, lead = ''): string {
  switch (l.code) {
    case 'joined': return t('rm.n.joined', { bot });
    case 'out': return lead ? t('rm.n.outLead', { bot, lead }) : t('rm.n.out', { bot });
    case 'about': return t(l.off ? 'rm.n.aboutOff' : 'rm.n.about');
    case 'quiet': return t('rm.n.quiet', { bot });
    case 'stopped': return l.bot ? t('rm.n.stopped', { bot }) : t('rm.n.stoppedAll');
    case 'workspace': return t('rm.n.workspace');
    case 'gone': return t('rm.n.gone', { bot });
    case 'money': return t('rm.n.money', { bot });
    case 'waits': return l.why === 'limit' && l.until ? whenWords('rm.n.waits.limitAt', l.until, { bot }) : t(l.why === 'owner' ? 'rm.n.waits.owner' : l.why === 'limit' ? 'rm.n.waits.limit' : l.why === 'slot' ? 'rm.n.waits.chat' : ['stood', 'budget', 'pause'].includes(l.why) ? 'rm.n.waits.you' : 'rm.n.waits.other', { bot });
    case 'no_answer': return NO[l.why] ? t(`rm.n.no.${NO[l.why]}`, { bot }) : withWords(l.why === 'error' ? 'rm.n.no.error' : l.why === 'engine' ? 'rm.n.no.engine' : 'rm.n.no.other', bot, l.words);
    default: { const said = oneLine(l.words || l.text, 300); return l.bot ? (said ? `${bot}: ${said}` : bot) : said; }
  }
}

/** What the workspace of a room is, for whoever waits in it: '' — it runs, or nobody knows better */
export function placeOf(ws: string): '' | 'starts' | 'down' {
  const s = data.project(ws)?.status ?? 'running', w = data.wakes() ? data.wakeOf(ws) : null;
  return data.startingOf(ws) || (s !== 'running' && w?.state === 'waking') ? 'starts' : ['stopped', 'stopping', 'failed'].includes(s) ? 'down' : '';
}
/** …and whether the owner's word starts it: the switch is on, nothing holds the wake and the last one did not fail */
export function wakes(ws: string): boolean { const w = data.wakes() ? data.wakeOf(ws) : null; return !!w?.on && w.state !== 'held' && w.last?.how !== 'failed'; }

export type Dot = '' | 'working' | 'waiting';
const WAITS: Record<string, [string, Dot]> = { owner: ['rm.w.owner', 'waiting'], stood: ['rm.w.stood', 'waiting'], budget: ['rm.w.budget', 'waiting'], pause: ['rm.w.pause', 'waiting'], slot: ['rm.w.chat', ''], busy: ['rm.w.busy', ''], spending: ['rm.w.spending', ''], settings: ['rm.w.settings', ''], engine: ['rm.w.engine', ''], silent: ['rm.w.silent', ''], files: ['rm.w.files', ''], money: ['rm.w.money', ''] };
/** Why a turn stands in line: two think at a time in all the rooms of a workspace. `list` — who is at work in this one, `others` — somebody is in another one */
function lineSays(bot: string, list: RoomTurn[], others: boolean): string {
  const here = list.filter((x) => x.state === 'thinks' || x.state === 'begins' || (x.state === 'waits' && ['silent', 'spending'].includes(x.why))).length;
  return t(here > 1 ? 'rm.w.line' : others ? (here ? 'rm.w.lineOne' : 'rm.w.lineTwo') : here ? 'rm.w.line' : 'rm.w.other', { bot });
}
/** A line at work: its words and the colour of its dot; `now` — the service's clock */
export function turnSays(x: RoomTurn, bot: string, ws: string, now: number, list: RoomTurn[] = [], others = false): { words: string; dot: Dot } {
  if (x.state === 'thinks') return { words: x.since > 0 ? t('rm.w.thinks', { bot, time: clock(now - x.since) }) : t('rm.w.begins', { bot }), dot: 'working' };
  if (x.state === 'begins' || x.state === 'line') { const at = placeOf(ws); return at ? { words: t(at === 'starts' || wakes(ws) ? 'rm.w.start' : 'rm.w.stopped', { bot }), dot: '' } : x.state === 'line' ? { words: lineSays(bot, list, others), dot: '' } : { words: t('rm.w.begins', { bot }), dot: 'working' }; }
  if (x.state === 'apart') return x.why === 'owner' ? { words: t('rm.w.apartYou', { bot }), dot: 'waiting' } : { words: t('rm.w.apart', { bot }), dot: 'working' };
  if (x.state === 'stopping') return { words: t('rm.w.stopping', { bot }), dot: '' };
  // (the service says that nobody answers there; why is known here)
  const down = x.why === 'silent' ? placeOf(ws) : ''; if (down) return { words: t(down === 'starts' ? 'rm.w.start' : 'rm.w.stopped', { bot }), dot: '' };
  if (x.why === 'limit') return { words: x.until ? whenWords('rm.w.limitAt', x.until, { bot }) : t('rm.w.limit', { bot }), dot: '' };
  const w = WAITS[x.why]; return { words: t(w?.[0] ?? 'rm.w.other', { bot }), dot: w?.[1] ?? '' };
}
/** at work, not waiting for anything — for "2 thinking, 3 waiting" */
export const thinks = (x: RoomTurn, ws: string): boolean => x.state === 'thinks' || x.state === 'stopping' || (x.state === 'begins' && !placeOf(ws)) || (x.state === 'apart' && x.why !== 'owner');
export function manySay(l: RoomTurn[], ws: string): string { const a = l.filter((x) => thinks(x, ws)).length, b = l.length - a; return a && b ? t('rm.w.many', { a, b }) : a ? t('rm.w.manyThink', { a }) : t('rm.w.manyWait', { b }); }
/** the same in one word, beside a member */
export function memberDoes(x: RoomTurn | undefined, ws: string): { words: string; dot: Dot } {
  if (!x) return { words: t('rm.m.quiet'), dot: '' }; const { dot } = turnSays(x, '', ws, 0);
  return dot === 'waiting' ? { words: t('rm.m.you'), dot } : thinks(x, ws) ? { words: t('rm.m.thinks'), dot: 'working' } : { words: t('rm.m.waits'), dot: '' };
}

/** "$0.38 for this request"; '' — it goes on, or nothing was spent and nothing is unknown */
export function sumWords(q: RoomReq | null | undefined): string {
  if (!q || q.state === 'open') return ''; if (!(q.cost_usd > 0)) return q.unpriced ? t('rm.sumNone') : ''; return t(q.unpriced ? 'rm.sumMore' : 'rm.sum', { sum: money(q.cost_usd) });
}
/** the day of a line, by this device's wall: "27 December", of another year with the year */
export function dayWords(at: number, now: number): string { const d = new Date(at * 1000); return fmt.date(d, { day: 'numeric', month: 'long', ...(d.getFullYear() === new Date(now * 1000).getFullYear() ? {} : { year: 'numeric' }) }); }
export const dayOf = (at: number): string => new Date(at * 1000).toDateString();

/** The right side of the line "Everyone answers"; `only` — the switch is on, and names at the start go past it */
export function whoSays(ids: string[], only: boolean, name: (id: string) => string): string {
  return ids.length === 1 ? t(only ? 'rm.a.only' : 'rm.a.one', { bot: name(ids[0]) }) : ids.length === 2 ? t(only ? 'rm.a.onlyTwo' : 'rm.a.two', { a: name(ids[0]), b: name(ids[1]) }) : tn('rm.a.n', ids.length);
}
export const costSays = (n: number): string => (n < 2 ? '' : t(`rm.a.cost${Math.min(6, n)}`));
/** …where there is room for a word alone */
export const shortCost = (n: number): string => (n < 2 ? '' : t(`rm.a.short${Math.min(6, n)}`));
