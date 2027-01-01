// A bot's place in a room of the bots where the room itself is not on the screen — a request in "Inbox", a task's card, the head of the chat —: what the room is
// called. The mark of a chat names the room by its id alone; its name is in the list of the rooms, which is read once more where it lacks one (`wantRoom`, from an
// effect of the place that says the name): the list follows the hub only while "Bots" are on the screen.
import { data, ui } from './state.svelte';
import { rooms } from './rooms.svelte';
import { toast, toasts } from './toast.svelte';
import { copyText } from './rooms/copy';
import { t } from './i18n';
import type { SessionInfo } from './api';

/** the rooms the list was read for, with when (ms): not again within half a minute */
const wanted = new Map<string, number>();
/** Room `id` is named somewhere: the list is read if it does not have it. False — it was read, and there is no such room; null — not known (nothing was read) */
export async function wantRoom(id: string): Promise<boolean | null> {
  if (rooms.one(id)) return true; if (data.knows('bot_rooms') === false || Date.now() - (wanted.get(id) ?? 0) < 30_000) return null;
  wanted.set(id, Date.now()); return (await rooms.read()) ? !!rooms.one(id) : null;
}
/** The name of room `id`. While the list does not have it — by the title of the bot's chat, which the service has made of the room's name and the bot's ("Release
1.4 · Pilot"); '' — not known */
export function roomName(id: string, chat?: Pick<SessionInfo, 'title' | 'bot'> | null): string {
  const name = rooms.one(id)?.name; if (name) return name; if (!chat?.title) return '';
  const bot = data.bot(chat.bot?.id)?.name, tail = bot ? ` · ${bot}` : ''; return tail && chat.title.endsWith(tail) ? chat.title.slice(0, -tail.length) : chat.title;
}

/** …as the place of a task or of an event: "the room 'Release 1.4'" */
export const roomCalled = (id: string, chat?: Pick<SessionInfo, 'title' | 'bot'> | null): string => { const name = roomName(id, chat); return name ? t('rm.taskAt', { room: name }) : t('rm.kind'); };

/** What the owner has written to a room and nobody has yet, as its page has it — the messages on their way and the field (rooms/open.svelte.ts says it here when that part of the app is there) */
export const textsOf: { ask: (room: string) => string[] } = { ask: () => [] };
let said: { room: string; at: number; toast: number; texts: string[] } | null = null;
/** Room `id` is gone — deleted on another device, or an old notification led to it: the list of bots in its place, and a word about it. `texts` — the messages to it that did not go: they can be
 *  copied, with what stands in its field. Several find it out at a time (the list, a reading, the outbox): it is said once */
export function roomGone(id: string, texts: string[] = []): void {
  const own = textsOf.ask(id); rooms.drop(id); if (ui.roomSel === id) ui.leaveRoom();
  const was = said?.room === id && Date.now() - said.at < 5000 ? said : null, all = [...new Set([...(was?.texts ?? []), ...texts, ...own])].filter(Boolean), words = all.join('\n\n');
  if (was) { if (all.length === was.texts.length) return; toasts.drop(was.toast); }
  said = { room: id, at: Date.now(), texts: all, toast: toast(t('rm.r.gone'), words ? 'bad' : 'info', words ? { label: t('rm.copyText'), run: () => void copyText(words).then(() => toast(t('md.copied'))) } : undefined, !!words) };
}
