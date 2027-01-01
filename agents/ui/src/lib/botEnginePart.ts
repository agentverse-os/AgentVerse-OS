// A bot's new engine in the owner's words: the question before it and what came of it for the main chat. A part of the app with words of its own
// (i18n/lazy/engine165.ts), loaded when a view has something of it to say: botEngine.svelte.ts.
import { addMessages, t } from './i18n';
import words from './i18n/lazy/engine165';
import { engineTitle } from './state.svelte';
import type { EngineSwitch } from './engineNext';
addMessages(words);
export { default as Ask } from './BotEngineAsk.svelte';
/** What came of the change, by its fields, in the words of the page */
export function saidWords(s: EngineSwitch): string {
  const p = { from: engineTitle(s.from), to: engineTitle(s.to), why: s.why.replace(/[.\s]+$/, '') };
  // (taken back before it went — the workspace is stopped, or the bot's settings are not written yet —: the chat has not left)
  if (s.state === 'waits' && s.from === s.to && (s.waits === 'workspace' || s.waits === 'settings')) return t(s.waits === 'workspace' ? 'eng.b.stays' : 'eng.b.kept', p);
  if (s.state === 'waits') return t(['workspace', 'settings', 'adapter'].includes(s.waits ?? '') ? `eng.b.${s.waits}` : 'eng.b.core', p);
  return t((s.state === 'again' || s.state === 'refused') && !p.why ? `eng.b.${s.state}0` : `eng.b.${s.state}`, p);
}
/** What saving the form with another engine will do to the main chat: the bot has none yet; its workspace's agent cannot change an engine; it goes along */
export const willWords = (engine: string, chat: boolean, old: boolean): string => (!chat || old ? t(chat ? 'eng.b.adapter' : 'eng.b.none', { to: engineTitle(engine) }) : t('eng.b.will', { engine: engineTitle(engine) }));
