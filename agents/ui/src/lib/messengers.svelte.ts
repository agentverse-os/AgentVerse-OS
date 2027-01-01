// The dialogue with the bots in the messengers, as the page has it: which messages of a chat came from there and whether their answers went back (`marks`), read
// when the chat is shown and at the frame of the hub that says they moved; what does not let a channel hear the owner, in words. Only with a service that names
// `bot_messengers`, of Slack `bot_slack`: over one of before nothing is asked and nothing is drawn.
import { SvelteMap } from 'svelte/reactivity';
import { agents, type ChannelBot, type MsgMark, type NotifyChannel } from './api';
import { fmt, t } from './i18n';
import { kindName } from './notify.svelte';
import { data, hubTaps } from './state.svelte';

export const messengersOn = (): boolean => data.knows('bot_messengers') === true;
export const slackOn = (): boolean => data.knows('bot_slack') === true;
/** Slack, an app of the owner's own: each bot has a channel there, not a topic */
export const inSlack = (c: { kind: string }): boolean => c.kind === 'slack_app';
/** The channels where the bots may answer: a private chat with a bot of Telegram, his app in Slack */
export const talkable = (c: NotifyChannel): boolean => (c.kind === 'telegram' || inSlack(c)) && c.can_talk === true;
/** A moment that is told as a time of the day; of another day with the day */
export function momentWords(ms: number): string { const d = new Date(ms); return d.toDateString() === new Date().toDateString() ? fmt.time(d) : `${fmt.date(d, { day: 'numeric', month: 'short' })}, ${fmt.time(d)}`; }
const WHY = new Set(['network', 'taken', 'webhook', 'revoked', 'core', 'store', 'telegram']), SLACK_WHY = new Set(['network', 'taken', 'scope', 'off', 'core', 'store', 'slack']);
/** Why the owner is not heard there; '' — he is */
export function silentWords(c: Pick<NotifyChannel, 'kind' | 'silent'>): string {
  const s = c.silent; if (!s) return ''; const at = { when: momentWords(s.since), words: s.words };
  if (inSlack(c)) return t(`msgr.sl.s.${s.why === 'revoked' ? (s.words === 'app' ? 'app' : 'bot') : s.why === 'scope' && s.words === 'connections:write' ? 'scopeApp' : SLACK_WHY.has(s.why) ? s.why : 'network'}`, at);
  return t(`msgr.s.${WHY.has(s.why) ? s.why : 'network'}`, at);
}
/** What stands under the name of a bot that answers in a messenger: his topic there, or his channel; `bad` — what is wrong with it */
export function placeWords(kind: string, b: ChannelBot): { text: string; bad: boolean } {
  if (kind !== 'slack_app') return b.error ? { text: t('msgr.topicBad', { e: b.error }), bad: true } : { text: b.topic ? t('msgr.topic', { name: b.topic }) : t('msgr.topicSoon'), bad: false };
  if (b.error) return { text: t('msgr.sl.roomBad', { e: b.error }), bad: true };
  return { text: b.left ? t('msgr.sl.left', { name: b.topic ?? '' }) : b.topic ? t('msgr.sl.room', { name: b.topic }) : t('msgr.sl.roomSoon'), bad: false };
}
export const viaName = (via: string): string => kindName(via === 'telegram' || via === 'slack' || via === 'slack_bot' || via === 'slack_app' ? via : 'telegram');

const key = (project: string, id: string) => `${project}/${id}`;
class Marks {
  #by = new SvelteMap<string, MsgMark[]>();
  /** the chats on the screen, how many places show each; a reading on its way, and whether one more was asked for meanwhile */
  #shown = new Map<string, number>(); #going = new Map<string, boolean>();
  constructor() {
    hubTaps.add((m) => {
      if (m.kind === 'bot_messenger' && typeof m.workspace === 'string' && typeof m.chat === 'string') { const k = key(m.workspace, m.chat); if (this.#shown.has(k)) void this.#read(m.workspace, m.chat); }
      // (what the hub said while there was no socket, or while this app fell behind, is lost)
      else if (m.kind === 'hub_open' || (m.kind === 'workspaces' && m.lagged === true)) for (const k of this.#shown.keys()) { const i = k.indexOf('/'); void this.#read(k.slice(0, i), k.slice(i + 1)); }
    });
  }
  of(project: string, id: string): MsgMark[] { return this.#by.get(key(project, id)) ?? []; }
  /** the chat is on the screen; what is returned takes it off */
  show(project: string, id: string): () => void {
    const k = key(project, id); this.#shown.set(k, (this.#shown.get(k) ?? 0) + 1); void this.#read(project, id);
    return () => { const n = (this.#shown.get(k) ?? 1) - 1; if (n > 0) this.#shown.set(k, n); else this.#shown.delete(k); };
  }
  async #read(project: string, id: string) {
    const k = key(project, id); if (this.#going.has(k)) { this.#going.set(k, true); return; }
    this.#going.set(k, false);
    try { do { this.#going.set(k, false); const r = await agents.messengerMarks(project, id); this.#by.set(k, Array.isArray(r?.marks) ? r.marks : []); } while (this.#going.get(k)); } catch { /* (what was read before stays: the next frame reads again) */ } finally { this.#going.delete(k); }
  }
}
export const msgMarks = new Marks();
