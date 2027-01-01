<!-- A room nobody has written in yet: the faces — a press asks that bot —, how it goes, and what the first answers cost. -->
<script lang="ts">
  import BotAvatar from '../BotAvatar.svelte';
  import { t } from '../i18n';
  import type { OpenRoom } from './open.svelte';
  let { r, onface }: { r: OpenRoom; onface: (bot: string) => void } = $props();
  const lead = $derived(r.shown ? r.bot(r.shown.lead) : null), other = $derived(r.bots.find((b) => b.id !== lead?.id) ?? lead);
</script>

<div class="room-feed"><div class="room-first">
  <div class="re-faces">{#each r.bots as b (b.id)}<button class="ghost re-face" title={t('rm.m.askBot', { bot: b.name })} aria-label={t('rm.m.askBot', { bot: b.name })} data-ask={b.id} onclick={() => onface(b.id)}><BotAvatar avatar={b.avatar} size={44} compact /><span>{b.name}</span></button>{/each}</div>
  <b>{t('rm.e.title')}</b>
  {#if lead && other}<p>{t('rm.e.how', { lead: lead.name, bot: other.name, every: t('rm.c.every') })}</p>{/if}
  <p class="muted">{t('rm.e.cost')}</p>
</div></div>
