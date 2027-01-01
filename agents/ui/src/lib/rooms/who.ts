/** Who answers a message of a room: the bots named at its start, "@all", else the switch and the lead. The service counts the same (agents/src/roomrules.rs
 * `to_whom`) and refuses a message that others would answer than the page showed; one table of examples checks both sides, who.cases.json. */
import { AND, EVERY } from '../i18n/said';

export interface Handle { id: string; name: string; slug: string }
/** What stands at the start of a text: the bots named there, each once, in their order; "@all" (`to` is empty then); where the last name ends */
export interface Named { to: string[]; all: boolean; at: number }

/** "@all" in the four languages of the interface, each of them always good: a message may wait for the network and the language change meanwhile. The service takes
 *  the `@` off the same four before a bot reads them (roomtext.rs `EVERY`): `every` of the table */
export { EVERY };
/** a name ends here: not inside a longer word, not before "-2" */
const ends = (rest: string) => !/^(?:[\p{L}\p{N}_]|-[\p{L}\p{N}])/u.test(rest);
/** between two names: spaces, commas, "and" before the next one */
const GAP = new RegExp(`^[\\s,;]*(?:${AND}\\s+(?=@))?`, 'iu');

export function namesAt(text: string, bots: Handle[]): Named {
  const words = [...EVERY.map((w) => ({ w, id: '' })), ...bots.flatMap((b) => [{ w: b.name, id: b.id }, { w: b.slug, id: b.id }])].filter((x) => x.w).sort((a, b) => b.w.length - a.w.length);
  const to: string[] = []; let all = false, at = 0, from = text.length - text.trimStart().length;
  while (text[from] === '@') {
    const rest = text.slice(from + 1), low = rest.toLowerCase();
    const hit = words.find((x) => low.startsWith(x.w.toLowerCase()) && ends(rest.slice(x.w.length)));
    if (!hit) break;
    if (!hit.id) all = true; else if (!to.includes(hit.id)) to.push(hit.id);
    at = from + 1 + hit.w.length; from = at + GAP.exec(text.slice(at))![0].length;
  }
  return { to: all ? [] : to, all, at };
}

/** The message begins with a name nobody has here — "@Sova", of a bot that is gone —, and is past it: while one is being typed it may become a name yet. It goes to whoever answers without a name, and he is to know */
export function strange(text: string, bots: Handle[]): boolean {
  const said = text.trimStart(); if (!/^@[\p{L}\p{N}_]/u.test(said) || namesAt(said, bots).at) return false; const low = said.slice(1).toLowerCase();
  return /^[^\s,;:.!?]+[\s,;:.!?]/.test(low) && ![...EVERY, ...bots.flatMap((b) => [b.name, b.slug])].some((w) => w.toLowerCase().startsWith(low));
}

/** The message is nothing but the names it begins with (`n`): it asks nobody anything. The service refuses such a one too (roomtext.rs `bare`) */
export const bare = (text: string, n: Named): boolean => n.at > 0 && /^[\s,;:.…—-]*$/.test(text.slice(n.at));

/** The bots that answer, in the order they begin, and whether the message is to everyone */
export function answers(room: { bots: string[]; lead: string; everyone: boolean }, named: Pick<Named, 'to' | 'all'>): { ids: string[]; all: boolean } {
  const lead = room.bots.filter((b) => b === room.lead);
  if (named.all || (room.everyone && !named.to.length)) return { ids: [...lead, ...room.bots.filter((b) => b !== room.lead)], all: true };
  return { ids: named.to.length ? [...new Set(named.to)].filter((b) => room.bots.includes(b)) : lead, all: false };
}
