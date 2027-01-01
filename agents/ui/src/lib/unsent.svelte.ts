// What the owner has written to a room and nobody there has yet, for wherever that room is not on the screen: its row in "Bots" says so in place of "quiet", and a
// message that was refused is told with the way to it — also one that was refused while the app was shut. In the room itself it stands in its place
// (rooms/RoomUnsent.svelte). The messages are kept and sent by outbox.ts. Before the service has this part (`room_files`) all is as it was.
import { untrack } from 'svelte';
import { data, hubTaps, ui } from './state.svelte';
import { roomSeen } from './botCalls.svelte';
import { rooms } from './rooms.svelte';
import { againFull, roomMessages, roomsUnsent } from './outbox';
import { roomApi, roomRefusal } from './roomsLite';
import { roomGone } from './roomPlace';
import { heldOf, heldRooms, keepHeld, onProgress } from './uploads';
import { t } from './i18n';
import { toast, toasts } from './toast.svelte';

class Unsent {
  /** by room; words alone that are on their way are not in it: they go in a moment */
  of = $state.raw<ReadonlyMap<string, 'sending' | 'offline' | 'refused'>>(new Map());
  #said = new Map<string, number>(); #looks = 0; #began = false;
  /** the rooms whose field has the words of a message the app was shut on before the outbox had it, until they are opened */
  #cut = new Set<string>();

  constructor() { hubTaps.add((m) => { if (m.kind === 'bot_room' && (m.n === null || m.whole === true)) void againFull(); }); }
  /** A message to `room` was refused, `e` says why. One notice for a room at a time */
  async tell(room: string, e: unknown): Promise<void> {
    const known = data.knows('room_files') === true; if (known && !rooms.list) await rooms.read(); if (roomSeen(room)) return; this.#drop(room);
    const name = rooms.one(room)?.name, why = roomRefusal(e), n = toast(known ? t('rm.row.notSent', { room: name ?? t('rm.add.room'), why }) : [name, why].filter(Boolean).join(': '), 'bad', { label: t('rq.call.open'), run: () => ui.openRoom(room) }); if (known) this.#said.set(room, n);
  }
  #drop(room: string) { const n = this.#said.get(room); if (n !== undefined) { this.#said.delete(room); toasts.drop(n); } }
  /** The room on the screen has it in its place: a notice would stand over the very buttons */
  seen(): void { const id = ui.roomSel; if (id && roomSeen(id)) untrack(() => { this.#drop(id); if (this.#cut.delete(id)) void this.look(); }); }
  async look() { const n = ++this.#looks, x = await roomsUnsent().catch(() => null); if (x && n === this.#looks) this.of = new Map([...x.of, ...[...this.#cut].map((id) => [id, 'refused'] as const)]); return x?.refused ?? []; }
  /** The app has begun, and the service is known to have this part. What was refused before is told now, once for a room; one that had no room for its files is tried again instead (App.svelte): it goes, or says so by itself */
  async begin(): Promise<void> {
    // (`onProgress`: what other windows have to say of the messages is heard from now on)
    if (this.#began) return; this.#began = true; const cut = heldRooms(), told = new Set<string>(); window.addEventListener('agents:outbox', () => void this.look()); onProgress(() => {});
    for (const x of await this.look()) { const room = x.room!.id; if (x.why === 'gone' || x.why === 'full' || told.has(room)) continue; told.add(room); await this.tell(room, Object.assign(new Error(x.error ?? ''), { why: x.why, body: { workspace: x.project } })); }
    // …and one the outbox never had: its files were being copied when the app was shut, or it stood behind a press in "Room". (It has gone all the same: the outbox has it, or the feed)
    for (const room of cut) {
      if (roomSeen(room)) continue; const l = heldOf(room), there = new Set((await roomMessages(room).catch(() => [])).map((x) => x.id));
      try { for (const x of (await roomApi.open(room, { limit: 50 })).lines) if (x.kind === 'owner') there.add(x.rid); } catch (e) { if ((e as { why?: string }).why === 'gone') { keepHeld(room, []); roomGone(room, l.map((x) => x.text)); continue; } }
      if (l.every((x) => there.has(x.rid)) || roomSeen(room)) continue; this.#cut.add(room); void this.look(); await this.tell(room, new Error(t('rm.row.cut')));
    }
  }
}
export const unsent = new Unsent();
