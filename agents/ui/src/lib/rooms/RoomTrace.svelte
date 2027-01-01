<!-- "What the bot read and did": the hidden chat of a bot in this room, read only, over the room — the whole of it on a phone, 720 px at the right on a computer.
     `line` — the answer it is opened from: the chat stands at its event; null — at its end. A press on what of the room is seen beside it closes it. Two cases
     have words in place of the chat: the workspace does not run, and the chat of an old answer that is not the bot's any more. -->
<script lang="ts">
  import { onMount } from 'svelte';
  import BotAvatar from '../BotAvatar.svelte';
  import Icon from '../Icon.svelte';
  import { t } from '../i18n';
  import { actions, ui } from '../state.svelte';
  import type { AnswerLine } from '../roomsLite';
  import { Pane } from './host';
  import type { OpenRoom } from './open.svelte';
  import { placeOf } from './say';
  let { r, bot, line, onclose }: { r: OpenRoom; bot: string; line: AnswerLine | null; onclose: () => void } = $props();
  const uid = $props.id(), b = $derived(r.bot(bot)), ws = $derived(r.shown?.workspace ?? ''), chat = $derived(line?.chat || b.chat);
  const at = $derived(placeOf(ws)), old = $derived(!chat || (!!line && line.chat !== b.chat));
  let back = $state<HTMLElement | null>(null);
  onMount(() => { back?.focus({ preventScroll: true }); });
  // (closed before the chat was there — the workspace did not run —: whoever opens that chat next is not led there)
  $effect(() => { const id = chat, seq = line?.seq; if (id && seq && !old) ui.focusSeq = { id, seq }; return () => { if (ui.focusSeq?.id === id) ui.focusSeq = null; }; });
</script>

<div class="rt-beside" role="presentation" onclick={onclose}></div>
<div class="room-trace" role="dialog" aria-modal="false" aria-labelledby="{uid}-h" tabindex="-1" data-trace={bot} data-trace-chat={chat} data-trace-seq={line?.seq}>
  <div class="top rt-head"><button class="icon ghost" bind:this={back} data-close aria-label={t('common.close')} title={t('common.close')} onclick={onclose}><Icon name="chevronLeft" /></button><BotAvatar avatar={b.avatar} size={28} compact /><div class="rt-name"><h2 id="{uid}-h">{t('rm.trace')}</h2><span>{b.name}</span></div></div>
  <div class="rt-body">
    {#if at || r.shown?.problem === 'workspace_gone'}
      <div class="empty rt-no" data-trace-no="stopped"><span class="ic"><Icon name="moon" size="l" /></span><b>{t('rm.t.stopped')}</b>{#if at}<button class="primary" aria-disabled={at === 'starts' || undefined} onclick={() => { if (at !== 'starts') void actions.startWorkspace(ws); }}><Icon name="play" size="s" />{t(at === 'starts' ? 'ask.starting' : 'panel.start')}</button>{/if}</div>
    {:else if old || b.gone}
      <div class="empty rt-no" data-trace-no="gone"><span class="ic"><Icon name="eye" size="l" /></span><b>{t(line && line.n < r.anew ? 'rm.t.anew' : 'rm.t.gone')}</b></div>
    {:else}{#key `${ws}:${chat}`}<Pane project={ws} id={chat} room={{ id: r.id, name: r.shown?.name ?? '' }} />{/key}{/if}
  </div>
</div>
