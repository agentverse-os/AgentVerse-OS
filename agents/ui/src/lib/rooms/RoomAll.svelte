<!-- Over the field: the faces of the bots — a press puts a name at the start of the message, a second one takes it away — and the line "Everyone answers": the
     switch, and at its right who answers what is being written in this moment; a message that begins with a name nobody has here says so. While the switch is on,
     the line of the price keeps its place: the row of faces would move under the finger that presses one. With the keyboard open the price stands behind who
     answers. What was refused is said under it. -->
<script lang="ts">
  import BotAvatar from '../BotAvatar.svelte';
  import { t } from '../i18n';
  import { ui } from '../state.svelte';
  import type { OpenRoom } from './open.svelte';
  import { costSays, shortCost, whoSays } from './say';
  import { strange, type Named } from './who';
  let { r, named, onface }: { r: OpenRoom; named: Named; onface: (bot: string) => void } = $props();
  const uid = $props.id();
  const room = $derived(r.shown), bots = $derived(r.bots), who = $derived(r.who(named)), on = $derived(!!room?.everyone);
  const right = $derived(who.ids.length ? whoSays(who.ids, on && named.to.length > 0, (id) => r.bot(id).name) : ''), cost = $derived(who.all ? costSays(who.ids.length) : '');
  const lost = $derived(!!right && !named.at && strange(r.draft.text, bots));
  async function flip() { if (!room) return; r.said = null; const no = await r.save({ everyone: !on }); if (no) r.said = { words: no, to: '' }; }
</script>

{#if bots.length > 1}
  <div class="room-picks" class:many={bots.length > 3} role="group" aria-label={t('rm.picks')}>
    {#each bots as b (b.id)}<button class="ghost rp" aria-pressed={named.to.includes(b.id)} aria-label={b.name} title={b.name} data-face={b.id} style="--len: {b.name.length}" onclick={() => onface(b.id)}><BotAvatar avatar={b.avatar} size={24} compact /><span>{b.name}</span></button>{/each}
  </div>
{/if}
<div class="room-all" class:on={on && bots.length > 1} data-everyone={on}>
  <!-- svelte-ignore a11y_click_events_have_key_events, a11y_no_static_element_interactions (the switch beside the words is what the keyboard presses) -->
  {#if bots.length > 1}<span class="ra-l"><span id="{uid}-l" onclick={() => void flip()}>{t('rm.a.label')}</span><button class="switch" class:on role="switch" aria-checked={on} aria-labelledby="{uid}-l" aria-busy={r.saving ? 'true' : undefined} data-all onclick={() => void flip()}></button></span>{/if}
  <span class="ra-who" class:lost aria-live="polite" data-who={who.ids.join(' ')}>{lost ? t('rm.a.nobody', { who: right }) : right}{#if cost}<span class="ra-short">{` · ${shortCost(who.ids.length)}`}</span>{/if}</span>
  {#if cost || (on && bots.length > 1)}<span class="ra-cost">{cost || '\u00a0'}</span>{/if}
  <div class="ra-no" role="alert">{#if r.said}<span>{r.said.words}</span>{#if r.said.to === 'models'}<button class="sm" onclick={() => { ui.popen = false; ui.section = 'models'; }}>{t('sec.models')}</button>{/if}{/if}</div>
</div>
