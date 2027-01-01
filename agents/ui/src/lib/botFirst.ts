// The first message of a bot just made: the form of a new bot gives it before the bot has a chat; when its main chat is known the text goes to
// the field of that chat, and the owner sends it — or changes it, or not. Between the two it is kept in the tab's storage (the owner may have
// written it himself: a reload loses nothing); a field in which something is written already is left as it is.
import { codeDraft } from './codeDrafts.svelte';

const key = (bot: string) => `agents.botfirst.${bot}`;
const waiting = new Map<string, string>();
export function keepFirst(bot: string, text: string) { if (!text.trim()) return; waiting.set(bot, text); try { sessionStorage.setItem(key(bot), text); } catch {} }
export function placeFirst(bot: string, project: string, session: string) {
  let text = waiting.get(bot) ?? null; try { text ??= sessionStorage.getItem(key(bot)); } catch {}
  if (text === null) return;
  waiting.delete(bot); try { sessionStorage.removeItem(key(bot)); } catch {}
  const d = codeDraft(`agents.draft.${project}:${session}`); if (!d.text.trim()) d.text = text;
}
