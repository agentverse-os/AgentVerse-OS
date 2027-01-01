// The one door from a room to the things of the app that stand around it: the card of a request, the pane of a chat, the outbox of the messages, where the owner is.
import { data, ui } from '../state.svelte';

/** A request for leave, a question or a plan of an engine, as "Inbox" has it; draws nothing once it was answered. `head` — what stands in place of its own */
export { default as RequestCard } from '../RequestCard.svelte';
/** The hidden chat of a bot, read only: the feed alone. `room` — whose place it is; null — of a room that is gone */
export { default as Pane } from '../SessionPane.svelte';
/** The owner's messages on their way: kept, then sent, one at a time in the order they were written. A change of the outbox is told by the event `agents:outbox` of the window */
export { againRoomMessage, dropRoomMessage, putRoomMessage, roomMessages, type OutboxItem as RoomItem } from '../outbox';
/** The room is gone: the list in its place and one word about it, whoever finds it out first; what of it was not sent can be copied (`textsOf` — what the open room has) */
export { roomGone, textsOf } from '../roomPlace';

export function openRoom(id: string): void { ui.openRoom(id); }
/** Out of room `id`: the list on a phone, on a computer what stood there before it. (The owner may have opened another one meanwhile: that one stays) */
export function leaveRoom(id: string): void { if (ui.roomSel === id) ui.leaveRoom(); }
/** Room `id` is what stands on the screen: the section, on a phone the view of it too */
export { roomSeen } from '../botCalls.svelte';
/** A card of "Inbox" was pressed: it goes at once and does not come back with an older frame */
export function answered(key: string): void { data.roomAnswered(key); }
/** the cards that stand over a room's one in "Inbox" and beside it: one that goes takes those under it up */
export const cardsOpen = (): number => data.asksOpen.length + data.flowsOpen.length + data.roomsOpen.length;
