<!-- "Messengers" of a bot's settings: a row for each chat of Telegram where the bots may answer — his topic there and a switch, or what is wrong —, one for each app
     of Slack — his channel there —, and under it, while he answers there, "Write first": whether what he says of his own accord comes there too; with none,
     "Connect", which leads to the settings, or "Move", when he has bound a group of Telegram. A setting of the channel, not of the form: it applies at once, and is
     in no draft. Only for a service that names `bot_messengers`; the row of Slack for one that names `bot_slack`. -->
<script lang="ts">
  import { onMount } from 'svelte';
  import { agents, type Bot, type NotifyChannel } from './api';
  import { kindName, notify } from './notify.svelte';
  import { inSlack, placeWords, silentWords, slackOn, talkable } from './messengers.svelte';
  import { msg, ui } from './state.svelte';
  import { t } from './i18n';
  let { bot }: { bot: Bot } = $props();
  onMount(() => { void notify.load(); });
  const all = $derived(notify.channels.filter(talkable));
  /** Telegram, and Slack where the service knows it: the chats of each, one after the other */
  const both = $derived([{ kind: 'telegram' as const, chats: all.filter((c) => !inSlack(c)) }, ...(slackOn() ? [{ kind: 'slack_app' as const, chats: all.filter(inSlack) }] : [])]);
  /** …there is one, but a group: its card in the settings moves it into the private chat */
  const group = $derived(notify.channels.some((c) => c.kind === 'telegram' && c.can_talk === false));
  const mine = (c: NotifyChannel) => c.bots?.find((b) => b.bot === bot.id);
  const isOn = (c: NotifyChannel) => c.enabled && c.talk === true && mine(c)?.on === true;
  /** what stands under the name of a chat: his topic, or that he does not answer there */
  const under = (c: NotifyChannel): string => { if (!c.enabled) return t('ntf.disabledCh'); if (!isOn(c)) return t('msgr.off'); const b = mine(c); return !b || b.error || (!b.topic && c.topics_error) ? '' : placeWords(c.kind, b).text; };
  /** …and what is wrong, in words; '' — nothing */
  const wrong = (c: NotifyChannel): string => { if (!isOn(c)) return ''; const b = mine(c); return silentWords(c) || (b?.error ? placeWords(c.kind, b).text : !b?.topic && c.topics_error ? t('msgr.topicsBad', { e: c.topics_error }) : ''); };
  let busy = $state(''); let said = $state('');
  async function flip(c: NotifyChannel) {
    if (busy || !c.enabled) return; busy = c.id; said = '';
    try { await agents.notifyChannelBot(c.id, bot.id, { on: !isOn(c) }); await notify.load(); } catch (e) { said = msg(e); } finally { busy = ''; }
  }
  /** (a service from before does not say: there is no such switch over it) */
  const writes = (c: NotifyChannel): boolean | undefined => (isOn(c) ? mine(c)?.first : undefined);
  async function flipFirst(c: NotifyChannel) {
    const key = `${c.id}:first`; if (busy) return; busy = key; said = '';
    try { await agents.notifyChannelBot(c.id, bot.id, { first: !writes(c) }); await notify.load(); } catch (e) { said = msg(e); } finally { busy = ''; }
  }
  function toSettings() { ui.settingsTab = 'notify'; ui.section = 'settings'; ui.popen = false; }
</script>

<div class="bm" data-bot-messengers>
  {#each both as m (m.kind)}
  {#each m.chats as c (c.id)}{@const w = wrong(c)}{@const u = under(c)}
    <div class="bm-row" data-channel={c.id}>
      <button type="button" class="bm-go" role="switch" aria-checked={isOn(c)} aria-label={t(inSlack(c) ? 'msgr.sl.switch' : 'msgr.switch', { name: bot.name })} aria-busy={busy === c.id || undefined} disabled={!c.enabled} onclick={() => flip(c)}>
        <span class="bm-n"><b>{kindName(m.kind)}{#if m.chats.length > 1}{' '}<span class="bm-c">· {c.name}</span>{/if}</b>{#if u}<small>{u}</small>{/if}</span><span class="switch" class:on={isOn(c)} aria-hidden="true"></span>
      </button>
      {#if w}<p class="bm-w" role="status">{w}</p>{/if}
      {#if writes(c) !== undefined}<button type="button" class="bm-go bm-first" role="switch" aria-checked={writes(c)} aria-label={t('msgr.first')} aria-describedby={`bm-first-${c.id}`} aria-busy={busy === `${c.id}:first` || undefined} onclick={() => flipFirst(c)}>
        <span class="bm-n"><b>{t('msgr.first')}</b><small id={`bm-first-${c.id}`}>{t(!writes(c) ? 'msgr.firstOff' : inSlack(c) ? 'msgr.sl.firstOn' : 'msgr.firstOn')}</small></span><span class="switch" class:on={writes(c)} aria-hidden="true"></span>
      </button>{/if}
    </div>
  {:else}
    {@const moves = m.kind === 'telegram' && group}
    {#if notify.loaded}<div class="bm-row bm-none" data-none={m.kind}><span class="bm-n"><b>{kindName(m.kind)}</b><small>{t(moves ? 'msgr.inGroup' : 'msgr.notYet')}</small></span><button type="button" class="sm bm-connect" aria-label={`${t(moves ? 'msgr.move' : 'msgr.connect')} ${kindName(m.kind)}`} onclick={toSettings}>{t(moves ? 'msgr.move' : 'msgr.connect')}</button></div>{/if}
  {/each}
  {/each}
  {#if !notify.loaded && notify.error}<p class="bm-w" role="alert">{notify.error}</p>{/if}
  <div class="live-slot" role="alert">{#if said}<p class="bm-w">{said}</p>{/if}</div>
  {#if all.length}<p class="bm-h">{#each both as m (m.kind)}{#if m.chats.length}{t(m.kind === 'slack_app' ? 'msgr.sl.through' : 'msgr.through')}{' '}{/if}{/each}{t('msgr.atOnce')}</p>{/if}
</div>

<style>
  .bm { display: grid; gap: 4px; min-width: 0; }
  .bm-row { min-width: 0; }
  .bm-row + .bm-row { border-top: 1px solid var(--line-1); }
  .bm-go, .bm-none { display: flex; align-items: center; justify-content: space-between; gap: 12px; width: 100%; height: auto; min-height: 44px; padding: 4px 2px; border: 0; background: transparent; color: var(--fg-1); text-align: start; white-space: normal; }
  .bm-go[aria-busy="true"] { opacity: .6; }
  .bm-go .switch { pointer-events: none; }
  .bm-n { flex: 1; display: grid; gap: 1px; min-width: 0; font-size: 13px; line-height: 1.35; overflow-wrap: anywhere; }
  .bm-n b { font-weight: 600; }
  .bm-c { font-weight: 400; color: var(--fg-3); }
  .bm-n small { font-size: 12px; color: var(--fg-3); }
  .bm-w { margin: 0; padding: 0 2px 4px; font-size: 12px; line-height: 1.4; color: var(--warn-text, var(--warn)); overflow-wrap: anywhere; min-width: 0; }
  .bm-h { margin: 0; padding: 0 2px; font-size: 11.5px; line-height: 1.4; color: var(--fg-3); overflow-wrap: anywhere; }
  .bm-connect { flex: none; }
  @media (pointer: coarse) { .bm-connect { min-height: 44px; } }
</style>
