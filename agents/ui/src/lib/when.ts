// When something goes by itself: a schedule of five fields read, written and said in words, its next starts, a time of the owner's clock. Taken out of
// flow/say.ts, which has the clock of the workflows and asks here; the schedule of a room has another clock, that of its own list. So whoever asks gives the
// clock. The words come with this module, before anything is drawn.
import { addMessages, fmt, lang, t } from './i18n';
import words from './i18n/lazy/when';
import { logic } from './logic.svelte';
addMessages(words);

/** The clock the schedules run by, as the service gives it: `now` — unix seconds, `offsets` — `[from, minutes east of UTC]`, the oldest first (none — this device's), `zone` — its name, '' — nobody has set one */
export interface Clock { now: number; offsets: [number, number][]; zone: string }

/** the wall of the owner's clock at `ts`, as a moment of UTC to be printed; his zone is not known — this device's */
function wall(ts: number, c: Clock): Date {
  const o = c.offsets; if (!o.length) return new Date(ts * 1000 - new Date(ts * 1000).getTimezoneOffset() * 60_000);
  let off = o[0][1]; for (const [from, min] of o) if (from <= ts) off = min; return new Date((ts + off * 60) * 1000);
}
/** two walls; `year` — a date of another year is said with it */
function said(d: Date, now: Date, year = false): string {
  const days = Math.round((Date.UTC(d.getUTCFullYear(), d.getUTCMonth(), d.getUTCDate()) - Date.UTC(now.getUTCFullYear(), now.getUTCMonth(), now.getUTCDate())) / 86_400_000);
  const time = d.toLocaleTimeString(lang.locale, { hour: '2-digit', minute: '2-digit', timeZone: 'UTC' }), other = year && Math.abs(days) > 180;
  return days === 0 ? t('fl.at.today', { time }) : days === 1 ? t('fl.at.tomorrow', { time }) : t('fl.at.date', { date: fmt.date(d, { day: 'numeric', month: 'short', timeZone: 'UTC', ...(other ? { year: 'numeric' } : {}) }), time });
}
/** "today at 03:00", "tomorrow at 03:00", "29 Dec at 03:00" — by the owner's clock, on which the schedules
run */
export const day = (ts: number, c: Clock): string => said(wall(ts, c), wall(c.now, c));
const daysTo = (ts: number, c: Clock): number => { const date = (x: Date) => Date.UTC(x.getUTCFullYear(), x.getUTCMonth(), x.getUTCDate()); return Math.round((date(wall(ts, c)) - date(wall(c.now, c))) / 86_400_000); };
/** the date alone, "25 Dec": what stands in a feed is read on another day too, so nothing there says
"tomorrow" */
export const dateWord = (ts: number, c: Clock): string => fmt.date(wall(ts, c), { day: 'numeric', month: 'short', timeZone: 'UTC', ...(Math.abs(daysTo(ts, c)) > 180 ? { year: 'numeric' } : {}) });
/** …"today", "yesterday", "tomorrow" — in the words of the browser —, else the date */
export const dayWord = (ts: number, c: Clock): string => { const days = daysTo(ts, c); return Math.abs(days) < 2 ? new Intl.RelativeTimeFormat(lang.locale, { numeric: 'auto' }).format(days, 'day') : dateWord(ts, c); };
/** …and the time alone: "14:15" */
export const clockWord = (ts: number, c: Clock): string => wall(ts, c).toLocaleTimeString(lang.locale, { hour: '2-digit', minute: '2-digit', timeZone: 'UTC' });
/** "31 Dec at 18:00", whatever day it is now */
export const dated = (ts: number, c: Clock): string => t('fl.at.date', { date: dateWord(ts, c), time: clockWord(ts, c) });

// ---------- schedules
export interface When { often: 'daily' | 'weekdays' | 'weekend' | 'weekly' | 'hourly' | 'own'; hour: number; minute: number; day: number }
const whole = (s: string, max: number): number | null => (/^\+?\d{1,3}$/.test(s) && Number(s) <= max ? Number(s) : null);
/** The five simple shapes, read here: logic.wasm may be missing. Anything else is `own`, as it is written; `day` — 0 is Sunday. */
export function readCron(cron: string): When {
  const own: When = { often: 'own', hour: 9, minute: 0, day: 1 }, f = cron.trim().split(/\s+/); if (f.length !== 5 || f[2] !== '*' || f[3] !== '*') return own;
  const minute = whole(f[0], 59); if (minute === null) return own; if (f[1] === '*') return f[4] === '*' ? { ...own, often: 'hourly', minute } : own;
  const hour = whole(f[1], 23); if (hour === null) return own; const base = { ...own, hour, minute }; const d = /^[0-7]$/.test(f[4]) ? Number(f[4]) % 7 : null;
  return f[4] === '*' ? { ...base, often: 'daily' } : f[4] === '1-5' ? { ...base, often: 'weekdays' } : f[4] === '0,6' || f[4] === '6,0' ? { ...base, often: 'weekend' } : d !== null ? { ...base, often: 'weekly', day: d } : own;
}
/** …and written; `own` has no shape of its own: '' */
export const writeCron = (w: When): string => ({ daily: `${w.minute} ${w.hour} * * *`, weekdays: `${w.minute} ${w.hour} * * 1-5`, weekend: `${w.minute} ${w.hour} * * 0,6`, weekly: `${w.minute} ${w.hour} * * ${w.day}`, hourly: `${w.minute} * * * *`, own: '' })[w.often];
/** "every day at 03:00", "mondays at 09:00", else as it is written */
export function cronWords(cron: string): string {
  const w = readCron(cron), two = (n: number) => String(n).padStart(2, '0'), hm = `${two(w.hour)}:${two(w.minute)}`;
  if (w.often === 'daily') return t('rt.cronDaily', { t: hm }); if (w.often === 'weekdays') return t('rt.cronWeekdays', { t: hm }); if (w.often === 'weekend') return t('rt.cronWeekend', { t: hm });
  if (w.often === 'weekly') return t('fl.cron.weekly', { day: t(`fl.cron.d${w.day}`), t: hm }); if (w.often === 'hourly') return t('rt.cronHourly', { m: two(w.minute) });
  const every = /^(?:\*\/(\d{1,2}) \*|0 \*\/(\d{1,2})) \* \* \*$/.exec(cron.trim().replace(/\s+/g, ' ')); return every ? t(every[1] ? 'rt.cronEveryMin' : 'rt.cronEveryH', { n: Number(every[1] ?? every[2]) }) : cron.trim();
}
/** A schedule that reads: five simple shapes here, the rest by the service's own code; without its module — five fields, and the service judges them. */
export const looksLikeCron = (cron: string): boolean => /^(?:[\d*,/+-]+\s+){4}[\d*,/+-]+$/.test(cron.trim()) || readCron(cron).often !== 'own';
/** The next starts by a schedule (unix seconds), counted by the service's own code; null — the module is not up. Asked again once a minute. */
const looked = new Map<string, number[]>();
export function nextStarts(cron: string, c: Clock, n = 3): number[] | null {
  const now = Math.floor(c.now / 60) * 60, zone = c.offsets, key = `${cron}|${n}|${now}|${JSON.stringify(zone)}`, ready = logic.ready; const was = looked.get(key); if (was) return was; if (!ready) return null;
  const a = logic.cron(cron, now, n, zone.length ? zone : [[0, -new Date().getTimezoneOffset()]]); if (!a) return null; const next = a.valid ? a.next : []; if (looked.size > 40) looked.clear(); looked.set(key, next); return next;
}
/** The next starts in a line: "tomorrow at 09:00, then 1 Jan at 09:00, 2 Jan at 09:00"; `brief` — what they share is said once: "today at 15:15, then 16:15 and
17:15", "1 Jan at 17:00, then 8 Jan and 15 Jan" */
export function startsWords(l: number[], c: Clock, brief = false): string {
  const [head, ...rest] = l, first = day(head, c); if (!rest.length) return first; const shared = (f: (ts: number, c: Clock) => string) => brief && rest.every((x) => f(x, c) === f(head, c)), short = shared(clockWord) ? dayWord : shared(dayWord) ? clockWord : null;
  return t('fl.z.next', { first, rest: short ? new Intl.ListFormat(lang.locale, { type: 'conjunction' }).format(rest.map((x) => short(x, c))) : rest.map((x) => day(x, c)).join(', ') });
}
/** the owner's zone when it is not this device's: its times are said by another clock than the one on the wall; '' — the same */
export function foreignZone(c: Clock): string { const z = c.zone; if (!z) return ''; const now = Date.now(); return wall(now / 1000, c).getTime() === new Date(now - new Date(now).getTimezoneOffset() * 60_000).getTime() ? '' : z; }

// ---------- once: a time of that clock as the wire has it, "2026-12-31 18:00". Not seconds: the offsets the page has end sooner than a year from now
/** …as a moment of UTC to be printed; null — there is no such date or time */
export function readAt(at: string): Date | null {
  const m = /^(\d{4})-(\d{2})-(\d{2}) (\d{2}):(\d{2})$/.exec(at); if (!m) return null; const [y, month, date, hour, minute] = m.slice(1).map(Number), d = new Date(Date.UTC(y, month - 1, date, hour, minute));
  return d.toISOString().slice(0, 16).replace('T', ' ') === at ? d : null;
}
/** …and written: what stands on that clock at `ts` */
export const writeAt = (ts: number, c: Clock): string => wall(ts, c).toISOString().slice(0, 16).replace('T', ' ');
/** "tomorrow at 18:00", "31 Dec at 18:00" */
export const atWords = (at: string, c: Clock): string => { const d = readAt(at); return d ? said(d, wall(c.now, c), true) : at; };
/** Why nothing can go at that time — the end of its key `fl.z.…`; '' — it can. By the minute, as the service judges it; `days` — how far ahead */
export function atFault(at: string, c: Clock, days: number): '' | 'noTime' | 'past' | 'far' { const d = readAt(at), ahead = d ? d.getTime() - wall(c.now, c).getTime() : 0; return !d ? 'noTime' : ahead <= 0 ? 'past' : ahead > days * 86_400_000 ? 'far' : ''; }
