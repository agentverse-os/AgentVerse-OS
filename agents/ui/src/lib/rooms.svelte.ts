// The list of the bots' rooms, always there: for "Bots", for a card of "Inbox" and for whoever needs the name of a room. The room itself — its feed, its field —
// is a part that comes when one is opened (rooms/open.svelte.ts).
import { hubTaps, money } from './state.svelte';
import { t, tn } from './i18n';
import { usd } from './flowsLite';
import { roomApi, roomRefusal, type RoomLeft, type RoomRow, type RoomToday } from './roomsLite';

/** one reading for all frames of so long; while "Bots" is not on the screen */
const GAP = 1000, AWAY = 5000;
const order = (a: RoomRow, b: RoomRow) => a.created_at - b.created_at || (a.id < b.id ? -1 : 1);

class Rooms {
  /** by the time they were made, then by their ids; null — not read yet */
  list = $state.raw<RoomRow[] | null>(null);
  max = $state(12);
  /** why the last reading failed: the list of before stays */
  error = $state('');
  #shown = false; #began = 0; #going: Promise<boolean> | null = null; #again = false; #timer: ReturnType<typeof setTimeout> | undefined;
  /** the rooms that are gone: an answer that was on its way does not bring one back */
  #gone = new Set<string>();
  /** what came first, counted here and not by the service's clock, which may be set back: when each row was taken last, and when a reading began */
  #turn = 0; #taken = new Map<string, number>();

  constructor() {
    hubTaps.add((m) => {
      // (…a room can be called otherwise by now: a chat, a task and what pops up name it by this list)
      if (m.kind === 'bot_room' && typeof m.room === 'string') { if (m.n === null) this.drop(m.room); else if (this.#shown) this.#soon(); else if (this.one(m.room)) this.#soon(AWAY); }
      // (what the hub said while there was no socket, or while this app fell behind, is lost)
      else if (this.#shown && (m.kind === 'hub_open' || (m.kind === 'workspaces' && m.lagged === true))) void this.read();
    });
  }
  /** "Bots" is on the screen and the service knows `bot_rooms`: read now, and at the frames */
  show(on: boolean) { const was = this.#shown; this.#shown = on; if (on && !was) { clearTimeout(this.#timer); this.#timer = undefined; void this.read(); } }
  #soon(gap = GAP) { if (this.#timer !== undefined) return; this.#timer = setTimeout(() => { this.#timer = undefined; void this.read(); }, Math.max(0, this.#began + gap - Date.now())); }
  /** true — read. One at a time; whoever asks meanwhile gets the answer of one more, begun after he asked */
  read(): Promise<boolean> {
    if (this.#going) { this.#again = true; return this.#going; }
    const go = async (): Promise<boolean> => {
      for (;;) {
        this.#again = false; this.#began = Date.now(); const turn = ++this.#turn; let ok = false;
        try {
          const r = await roomApi.list(), had = new Map((this.list ?? []).map((x) => [x.id, x]));
          // (a room heard of while this answer was on its way is newer than it)
          this.list = r.rooms.filter((x) => !this.#gone.has(x.id)).map((x) => ((this.#taken.get(x.id) ?? 0) > turn ? had.get(x.id) ?? x : x)).sort(order);
          this.max = r.max; this.error = ''; ok = true;
        } catch (e) { this.error = roomRefusal(e); }
        if (!this.#again) return ok;
      }
    };
    return (this.#going = go().finally(() => { this.#going = null; }));
  }
  of(ws: string): RoomRow[] { return (this.list ?? []).filter((r) => r.workspace === ws); }
  one(id: string | null | undefined): RoomRow | null { return id ? this.list?.find((r) => r.id === id) ?? null : null; }
  /** a row out of any answer about one room; a list that was not read yet stays so */
  take(row: RoomRow) { this.#taken.set(row.id, ++this.#turn); if (this.list && !this.#gone.has(row.id)) this.list = [...this.list.filter((r) => r.id !== row.id), row].sort(order); }
  /** the room is gone */
  drop(id: string) { this.#gone.add(id); if (this.one(id)) this.list = this.list!.filter((r) => r.id !== id); }
}
export const rooms = new Rooms();

/** What a room that stands says, in the room and in "Inbox" alike: `under` — a line under the title, `asks` — what did not go, each a line of its own; `add` — the button adds money */
export function standSays(c: { why: string; most: number; left: RoomLeft[]; today: RoomToday }, name: (bot: string) => string): { title: string; under: string; asks: string[]; button: string; add: boolean } {
  const { usd: spent, limit_usd, added_usd } = c.today, limit = limit_usd + added_usd, whom = (l: RoomLeft[]) => [...new Set(l.map((x) => x.bot))].map(name).join(', ');
  const asks = c.left.filter((l) => l.text).map((l) => (l.by && l.by !== 'owner' ? t('rm.s.left', { by: name(l.by), bot: name(l.bot), text: l.text }) : `${name(l.bot)}: ${l.text}`));
  const says = (title: string, under = '', lines: string[] = [], add = false) => ({ title, under, asks: lines, button: add ? t('rm.s.add', { sum: usd(limit_usd) }) : t('rm.s.go'), add });
  if (c.why === 'last') return says(t('rm.s.after'), '', asks);
  if (c.why === 'workspace') return says(t('rm.s.workspace'), c.left.length ? t('rm.s.notDone', { bots: whom(c.left) }) : '');
  // (a limit that was raised meanwhile, and one of yesterday, hold nothing any more)
  if (c.why === 'day') { const full = limit > 0 && spent >= limit; return says(full ? t('rm.s.day', { sum: money(spent), limit: usd(limit) }) : t('rm.s.dayOver'), ([[true, 'rm.s.notDone'], [false, 'rm.s.notBegun']] as const).map(([cut, key]) => whom(c.left.filter((l) => l.cut === cut)) && t(key, { bots: whom(c.left.filter((l) => l.cut === cut)) })).filter(Boolean).join('. '), [], full && limit_usd > 0); }
  return says(tn('rm.s.asks', c.most), [t('rm.s.why'), c.left.length > 1 ? t('rm.s.lasts', { n: c.left.length }) : c.left.length ? t('rm.s.last') : ''].filter(Boolean).join('. '), asks);
}
