// What this device keeps of a room: what the owner is writing there — a phone puts an app away by itself, and his text with it —, the instructions for all he has
// typed and not saved, and how far he has read it. One record for a room in the storage of the browser; it goes with the room, and with everything of the owner's
// when he signs out (ownerData.ts takes whatever begins with `agents.draft.`). The files that stand in the field, and the messages he has sent and no outbox has
// yet, are kept under names of their own, with their bytes: ../uploads.ts.
import { forgetting } from '../ownerData';

const KEY = 'agents.draft.room:';
/** `at` — the version of the instructions they were begun from */
export interface Typed { text: string; at: number }
export interface Kept { text: string; /** the last line that was in sight here to its end; 0 — the room was never read on this device */ seen: number; about: Typed | null }
const typed = (v: unknown): Typed | null => { const o = v as Partial<Typed> | null; return typeof o?.text === 'string' && Number.isSafeInteger(o.at) ? { text: o.text, at: o.at! } : null; };
/** (the page of "Room" alone kept the texts that waited behind a press here, `behind`: they stand before what he was writing then. The first change of the record takes them into its text) */
const earlier = (v: unknown): string[] => { const l = (v as { behind?: unknown } | null)?.behind; return Array.isArray(l) ? l.filter((x) => typeof x === 'string') : []; };
export function keptOf(id: string): Kept {
  try { const v = JSON.parse(localStorage.getItem(KEY + id) ?? 'null') as Partial<Kept> | null; return { text: [...earlier(v), typeof v?.text === 'string' ? v.text : ''].filter(Boolean).join('\n\n'), seen: Number.isSafeInteger(v?.seen) && v!.seen! > 0 ? v!.seen! : 0, about: typed(v?.about) }; } catch { return { text: '', seen: 0, about: null }; }
}
export function keep(id: string, v: Partial<Kept>): void {
  try {
    if (forgetting()) return; const was = keptOf(id), { about, ...now } = { ...was, ...v }; if (now.text === was.text && now.seen === was.seen && about?.text === was.about?.text && about?.at === was.about?.at) return;
    // (nothing typed leaves no key: a page of before reads what it knows)
    if (now.text || now.seen || about) localStorage.setItem(KEY + id, JSON.stringify({ ...now, ...(about ? { about } : {}) })); else localStorage.removeItem(KEY + id);
  } catch { /* the device keeps nothing */ }
}
export function letGo(id: string): void { try { localStorage.removeItem(KEY + id); } catch { /* as above */ } }
/** `ids` — the rooms there are: what is kept of any other is of one that was deleted elsewhere */
export function keepOnly(ids: string[]): void {
  try { for (const k of Object.keys(localStorage)) if (k.startsWith(KEY) && !ids.includes(k.slice(KEY.length))) localStorage.removeItem(k); } catch { /* as above */ }
}
