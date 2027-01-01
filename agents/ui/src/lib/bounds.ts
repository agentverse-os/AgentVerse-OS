// A number a workspace gave, read within what can be true: the hub and the service's copy let any safe integer through, and
// `Date` holds less — a time past its range is "Invalid Date", one of 1970 is "1 Jan"; a sum or a count may be any number at
// all. One function for every such number of the bots' waits and budgets: a time, a sum of dollars, a count. What it does not
// let through is said without the number, never with a wrong one.
/** 2020-01-01T00:00:00Z: no time of a bot is earlier */
const EARLIEST = 1_577_836_800;
/** a time a year ahead is the latest one can be (a wait is up to seven days, a held wake — a midnight) */
const YEAR_AHEAD = 366 * 86400;
/** the largest sum of dollars said (a budget is up to $1000) */
const USD_MAX = 1_000_000;
/** What `v` is, when it can be true, else null: `time` — seconds (the contract sends milliseconds; a number up to 10^11 reads as
 *  seconds), from 2020 to a year from now by this device's clock; `usd` — a sum from $0 to $1 000 000; `count` — a whole
 *  number from 0, a safe integer */
export function bounded(v: unknown, kind: 'time' | 'usd' | 'count'): number | null {
  if (typeof v !== 'number' || !Number.isFinite(v)) return null;
  if (kind === 'usd') return v >= 0 && v <= USD_MAX ? v : null;
  if (kind === 'count') return Number.isSafeInteger(v) && v >= 0 ? v : null;
  const s = Math.floor(v > 1e11 ? v / 1000 : v);
  return s >= EARLIEST && s <= Date.now() / 1000 + YEAR_AHEAD ? s : null;
}
