// What the schedule of a room says: when, who answers, how the last run went, how many times a day and for how much. The words are those of i18n/lazy/roomsJobs.ts
// and of rooms.ts (how a run ended), the times are the owner's clock as the list gives it. A code this build does not know is not said.
import { lang, t, tn } from '../i18n';
import { usd } from '../flowsLite';
import { money } from '../state.svelte';
import { answers } from './who';
import { atWords, clockWord, cronWords, dateWord, day, dayWord, nextStarts, readCron, type Clock } from '../when';
import { whoSays } from './say';
import type { Asks, JobChange, RoomJob, RoomJobs, RoomLive, RoomRun } from '../roomsLite';

type Room = { bots: string[]; lead: string };
/** The clock of the list, going on by `now`, the service's. Nobody has set a zone: it is the server's, called by its distance from UTC — a zone like this device's is not named at all (when.ts `foreignZone`) */
export function clockOf(l: RoomJobs | null, now: number): Clock {
  if (!l) return { now, offsets: [], zone: '' }; if (l.zone) return { now, offsets: l.offsets, zone: l.zone };
  let m = l.offsets[0]?.[1] ?? 0; for (const [from, min] of l.offsets) if (from <= now) m = min; const a = Math.abs(m), two = (n: number) => String(n).padStart(2, '0');
  return { now, offsets: l.offsets, zone: m ? `UTC${m < 0 ? '−' : '+'}${two(Math.floor(a / 60))}:${two(a % 60)}` : 'UTC' };
}
/** one of the five fields as numbers; null — it does not read */
const SPAN = [[0, 59], [0, 23], [1, 31], [1, 12], [0, 7]];
function fieldOf(s: string, i: number): number[] | null {
  const [lo, hi] = SPAN[i], out = new Set<number>();
  for (const p of s.split(',')) {
    const m = /^(?:(\*)|(\d{1,2})(?:-(\d{1,2}))?)(?:\/(\d{1,2}))?$/.exec(p); if (!m) return null; const step = Number(m[4] ?? 1), top = i === 4 ? 6 : hi, a = m[1] ? lo : Number(m[2]), b = m[1] ? top : m[3] !== undefined ? Number(m[3]) : m[4] ? top : a;
    if (!step || a < lo || b > hi || a > b) return null; for (let v = a; v <= b; v += step) out.add(i === 4 ? v % 7 : v);
  }
  return [...out].sort((x, y) => x - y);
}
/** A schedule in words, whatever a bot has put into it: "every day at 09:00 and 18:00", "on Mondays and Thursdays at 08:30", "on weekdays every hour from 09:00 to
 *  18:00", "on day 1 of every month at 10:00"; '' — there are no simple words for it. Its five fields stand in their own field of the form, and nowhere else (the
 *  workflows have when.ts `cronWords`) */
function plainly(cron: string): string {
  // (in the words of the picker: "on weekdays", where the workflows say "Mon–Fri")
  const at_ = (days: string, time: string) => t('fl.cron.weekly', { day: days, t: time }), w = readCron(cron); if (w.often === 'weekdays' || w.often === 'weekend') return at_(t(`fl.f.${w.often}`), `${String(w.hour).padStart(2, '0')}:${String(w.minute).padStart(2, '0')}`);
  if (w.often !== 'own') return cronWords(cron); const f = cron.trim().split(/\s+/); if (f.length !== 5) return ''; const [m, h, dom, mon, dow] = f.map(fieldOf); if (!m || !h || !dom || !dow || mon?.length !== 12) return '';
  const every = dow.length === 7, monthly = dom.length === 1; if (monthly ? !every : dom.length !== 31) return ''; const list = (l: string[]) => new Intl.ListFormat(lang.locale, { type: 'conjunction' }).format(l), hm = (x: number) => `${String(Math.floor(x / 60)).padStart(2, '0')}:${String(x % 60).padStart(2, '0')}`;
  const at = h.flatMap((a) => m.map((b) => a * 60 + b)), days = dow.join(), work = days === '1,2,3,4,5', rest = days === '0,6', named = () => list([1, 2, 3, 4, 5, 6, 0].filter((d) => dow.includes(d)).map((d) => t(`fl.cron.d${d}`)));
  // so often, all day long or from one hour to another
  const gap = at[1] - at[0], even = at.length > 2 && at.every((x, i) => !i || x - at[i - 1] === gap), round = even && 1440 - at[at.length - 1] + at[0] === gap && (gap <= 60 || !at[0]), often = !even ? '' : gap === 60 ? (round ? t('rt.cronHourly', { m: hm(at[0]).slice(3) }) : t('fl.f.hourly')) : gap < 60 ? t('rt.cronEveryMin', { n: gap }) : gap % 60 ? '' : t('rt.cronEveryH', { n: gap / 60 });
  if (!monthly && even && often && (round || at.length > 4)) return [every ? '' : work ? t('fl.f.weekdays') : rest ? t('fl.f.weekend') : named(), round ? often : t('rm.j.span', { every: often, a: hm(at[0]), b: hm(at[at.length - 1]) })].filter(Boolean).join(' ');
  if (at.length > 4) return ''; const s = list(at.map(hm)); return monthly ? t('rm.j.monthly', { day: dom[0], t: s }) : every ? t('rt.cronDaily', { t: s }) : at_(work ? t('fl.f.weekdays') : rest ? t('fl.f.weekend') : named(), s);
}
/** …"a schedule of your own" in place of what has no words, with the next start, when it is known */
const scheduleWords = (cron: string, next: number | null, c: Clock): string => plainly(cron) || `${t('fl.f.own')}${next ? `, ${t('rm.j.next', { when: day(next, c) })}` : ''}`;
/** …in the feed, where "by the schedule" and "puts into the schedule" stand before it: what has no words is left out, or its next
start said */
export const feedWords = (cron: string, next: number | null = null, c: Clock | null = null): string => plainly(cron) || (next && c ? t('rm.j.next', { when: day(next, c) }) : '');
/** "every day at 09:00", "once, 31 Dec at 18:00" */
export const whenSays = (j: Pick<RoomJob, 'schedule' | 'at_local' | 'next'>, c: Clock): string => (j.schedule ? scheduleWords(j.schedule, j.next, c) : t('rm.j.once', { at: atWords(j.at_local, c) }));

/** Whom a run asks now: the lead first where all are asked; of those who are named the ones who are here, and with none of them the lead (4, B 8). "Everyone
answers" of the room changes nothing */
export function whomOf(asks: Asks, room: Room | null): string[] {
  if (!room) return []; const lead = { ...room, everyone: false }; if (!Array.isArray(asks)) return answers(lead, { to: [], all: asks === 'all' }).ids;
  const here = answers(lead, { to: asks, all: false }).ids; return here.length ? here : answers(lead, { to: [], all: false }).ids;
}
export const askSays = (asks: Asks, room: Room | null, name: (id: string) => string): string => { if (asks === 'all') return t('rm.j.allAnswer'); const l = whomOf(asks, room); return l.length ? whoSays(l, false, name) : ''; };

const ENDS: Record<string, string> = { going: 'rm.j.going', answered: 'rm.j.answered', quiet: 'rm.j.quiet', failed: 'rm.j.failed', stands: 'rm.j.stands', stopped: 'rm.j.stopped' };
const NO = ['busy', 'stands', 'money', 'workspace', 'paused', 'spending', 'off', 'budget', 'you', 'day_limit', 'out', 'missed', 'expired'], WAY = ['busy', 'stands', 'you'];
/** what is in the way of a run now; '' — nothing this build has a word for */
const wayOf = (why: string): string => (WAY.includes(why) ? t(`rm.j.way.${why}`) : NO.includes(why) ? t(`rm.j.no.${why}`) : '');
/** "today at 09:00 waits: the room is waiting for you" — a run whose time has come and that has not gone yet; '' —
none waits */
export const waitsSay = (j: RoomJob | null, c: Clock): string => { const w = j?.waits, why = w ? wayOf(w.why) : ''; return why ? t('rm.j.waits', { when: day(w!.due, c), why }) : ''; };
/** "Queue check: not started, the bot's daily limit" — his press, taken back by what the workspace alone knows */
export const notRun = (j: RoomJob): string => t('rm.j.notRun', { name: j.name, why: NO.includes(j.last?.why ?? '') ? t(`rm.j.no.${j.last!.why}`) : t('rm.j.failed') });
/** "not turned off: no connection" — a switch that has not turned; '' — none */
export const stuckSays = (x: { on: boolean; why: string } | undefined): string => (x ? t(x.on ? 'rm.j.notOn' : 'rm.j.notOff', { why: small(x.why) }) : '');
/** a sentence that goes on behind a colon */
export const small = (s: string): string => (/^\p{Lu}\p{Ll}/u.test(s) ? s[0].toLowerCase() + s.slice(1) : s);
/** what stands there now of what he has typed anew: "every day at 09:00" */
export const nowSays = (j: RoomJob, b: JobChange, c: Clock, room: Room | null, name: (id: string) => string): string => [b.text !== undefined ? `«${j.name}»` : '', b.asks !== undefined ? askSays(j.asks, room, name) : '', b.schedule !== undefined || b.at !== undefined ? whenSays(j, c) : ''].filter(Boolean).join(' · ');
/** "Saved · tomorrow at 10:30" */
export const savedSays = (j: RoomJob | null, c: Clock): string => (j && !j.enabled ? t('rm.j.savedOff') : j?.next ? t('rm.j.saved', { when: day(j.next, c) }) : t('rm.j.savedBare'));
/** how it ended: "an answer", "skipped: the room was waiting for you" */
export const endSays = (x: RoomRun): string => (x.status === 'skipped' ? (NO.includes(x.why) ? t('rm.j.skipped', { why: t(`rm.j.no.${x.why}`) }) : t('rm.j.skipped', { why: '' }).replace(/[\s:]+$/, '')) : ENDS[x.status] ? t(ENDS[x.status]) : '');
/** the limit of the room for a day: "$5,00", "no" */
export const limitSays = (d: RoomLive['today'] | null | undefined): string => (!d?.limit_usd ? t('rm.m.none') : d.added_usd ? t('rm.m.added', { limit: usd(d.limit_usd), added: usd(d.added_usd) }) : usd(d.limit_usd));
/** it did not do what it was for: he may have to do something about it */
export const amiss = (x: RoomRun): boolean => ['skipped', 'failed', 'stands'].includes(x.status);
/** "$0,14", with what is not in it; '' — it cost nothing, or nobody knows */
export const costOf = (x: RoomRun): string => (x.cost_usd > 0 ? (x.unpriced ? `${money(x.cost_usd)} ${t('rm.m.unpriced')}` : money(x.cost_usd)) : '');
/** it goes several times a day: the time of a run says more than its day */
const often = (schedule: string): boolean => ['hourly', 'own'].includes(readCron(schedule).often);
/** the moment of a past run in the list: "today", "14:15", "25 Dec" */
function ago(ts: number, schedule: string, c: Clock): string { const d = dayWord(ts, c); return !schedule || !often(schedule) ? d : d === dayWord(c.now, c) ? clockWord(ts, c) : `${d} ${clockWord(ts, c)}`; }
/** …and in its history: "today 14:15", "25 Dec 17:00" */
export const ranAt = (ts: number, c: Clock): string => `${dayWord(ts, c)} ${clockWord(ts, c)}`;

/** The two last lines of a job in the list: who answers or who has set it, with how the last run went or when the next one goes; and what went amiss, in a line of its own */
export function rowSays(j: RoomJob, c: Clock, room: Room | null, name: (id: string) => string): { who: string; warn: string } {
  const bot = j.made_by === 'bot', who = bot ? t('rm.j.by', { bot: name(j.bot) }) : askSays(j.asks, room, name), x = j.last, sum = x && x.status === 'answered' ? costOf(x) : '', join = (...l: string[]) => l.filter(Boolean).join(' · ');
  if (j.done) return { who: join(who, t('rm.j.over'), x ? [endSays(x), sum].filter(Boolean).join(', ') : ''), warn: '' };
  if (!j.enabled) return { who: bot ? join(who, t('rm.j.off')) : t('rm.j.off'), warn: '' }; if (j.held) return { who, warn: t('rm.j.held', { bot: name(j.bot) }) };
  // (what waits says so in place of how the last one went: that one is not what he looks for)
  const waits = waitsSay(j, c); if (waits) return { who, warn: waits };
  const next = j.next && j.schedule && plainly(j.schedule) ? t('rm.j.next', { when: often(j.schedule) ? day(j.next, c) : dayWord(j.next, c) }) : '', words = x ? endSays(x) : '';
  if (!x || !words) return { who: join(who, next), warn: '' }; const when = ago(x.due, j.schedule, c);
  return amiss(x) ? { who: join(who, next), warn: x.status === 'skipped' ? `${when} ${words}` : `${when}: ${words}` } : { who: join(who, `${when}: ${[words, sum].filter(Boolean).join(', ')}`), warn: '' };
}

const seen = new Map<string, { times: number; gap: number }>();
/** How many times it goes on a day it goes at all, by the week that comes, and the least time between two of them, seconds. `times` 0 — not every day, nothing is said of a day; null — the module of schedules is not up, or it does not read */
export function rateOf(cron: string, c: Clock): { times: number; gap: number } | null {
  const w = readCron(cron).often; if (w !== 'own') return { times: w === 'hourly' ? 24 : w === 'daily' ? 1 : 0, gap: 3600 };
  const at = Math.floor(c.now / 3600), key = `${cron}|${at}|${c.zone}`, was = seen.get(key); if (was) return was; let from = at * 3600, gap = Infinity, last = 0; const end = from + 7 * 86_400, days = new Map<string, number>();
  for (;;) { const l = nextStarts(cron, { ...c, now: from }, 10); if (!l) return null; const news = l.filter((x) => x > last && x < end); for (const x of news) { if (last) gap = Math.min(gap, x - last); last = x; const d = dayWord(x, c); days.set(d, (days.get(d) ?? 0) + 1); } if (news.length < 10 || gap < 900) break; from = last; }
  // (a day the week began or ended in is not a whole one: the fullest of them speaks for all)
  const most = Math.max(0, ...days.values()), out = { times: most > 1 || days.size >= 7 ? most : 0, gap }; if (seen.size > 60) seen.clear(); seen.set(key, out); return out;
}
/** "24 times a day, about $0.24", by the last run that has cost anything; '' — nothing to say */
export function daySays(times: number, one: number): string { return !times ? '' : one > 0 ? tn('rm.j.perDay', times, { sum: money(times * one) }) : times > 1 ? tn('rm.j.times', times) : ''; }
/** the price of the last run that is over and was not skipped */
export const lastCost = (j: RoomJob | null, runs: RoomRun[] | undefined): number => (runs?.length ? runs : j?.last ? [j.last] : []).find((x) => x.status !== 'going' && x.status !== 'skipped')?.cost_usd ?? 0;

/** "Run now": a run by hand is for the moment of the press, one of the clock for a whole minute (`due`) */
export const byHand = (due: number): boolean => due % 60 !== 0;
/** The wall of this device, on which every time of the feed is said */
export const wallHere = (now: number): Clock => ({ now, offsets: [], zone: '' });
/** a time in line `at` of the feed: its day stands over it, another one is said */
export const timeIn = (ts: number, at: number, c: Clock): string => { const d = dateWord(ts, c); return d === dateWord(at, c) ? clockWord(ts, c) : `${clockWord(ts, c)}, ${d}`; };
