<!-- A card of the group `rooms` of "Inbox": a room that stands until the owner presses or writes — whose it is, why it stands, what did not go, and the button of
     the room itself. A press that was taken, here or on another device, takes the card away at once; a refusal is said under the button. -->
<script lang="ts">
  import { tick } from 'svelte';
  import Icon from './Icon.svelte';
  import RoomFaces from './RoomFaces.svelte';
  import { t } from './i18n';
  import { data } from './state.svelte';
  import { toast } from './toast.svelte';
  import { holdPresses } from './flowsLite';
  import { roomApi, roomRefusal, type RoomCard } from './roomsLite';
  import { rooms, standSays } from './rooms.svelte';
  import { answered, cardsOpen, openRoom } from './rooms/host';
  let { c }: { c: RoomCard } = $props();
  let card = $state<HTMLElement | null>(null), busy = $state(false), no = $state('');
  const name = (id: string) => data.bot(id)?.name ?? t('rm.add.bot');
  const says = $derived(standSays(c, name)), faces = $derived(c.bots.map((id) => ({ avatar: data.bot(id)?.avatar ?? '', name: name(id) })));
  /** a card that goes — answered here or elsewhere — takes this one up, under the finger that was at it: its button costs money */
  let many = 0; $effect(() => { const n = cardsOpen(); if (n < many) holdPresses(); many = n; });
  /** the card goes with the button the owner was at: he is at the next one then, or at the head of the column */
  async function gone() {
    const all = [...document.querySelectorAll<HTMLElement>('[data-room-card]')], i = card ? all.indexOf(card) : -1, next = all[i + 1] ?? all[i - 1] ?? document.querySelector<HTMLElement>('[data-inbox-wait-head]');
    holdPresses(); answered(c.key); await tick(); if (!document.activeElement || document.activeElement === document.body) next?.focus();
  }
  async function go() {
    if (busy) return; busy = true; no = '';
    try { const r = await roomApi.goOn(c.room, c.request); rooms.take(r.room); await gone(); }
    catch (e) { const why = (e as { why?: string }).why; if (why === 'late' || why === 'gone') { toast(roomRefusal(e), 'info'); await gone(); } else no = roomRefusal(e); }
    finally { busy = false; }
  }
</script>

<div class="item card-s rm-card" tabindex="-1" bind:this={card} data-room-card={c.key} data-room-why={c.why}>
  <div class="who"><RoomFaces bots={faces} size={18} /><span class="ask-task rm-whose"><b>{c.name}</b></span><span class="rm-at">{c.project}</span><span class="sp"></span><button class="xs ghost" data-room-open aria-label="{t('inbox.open')}: {c.name}" onclick={() => openRoom(c.room)}>{t('inbox.open')} <Icon name="arrowUR" size="s" /></button></div>
  <p class="rm-t">{says.title}</p>
  {#if says.under}<p class="rm-u">{says.under}</p>{/if}
  {#each says.asks as a, i (i)}<p class="rm-a">{a}</p>{/each}
  {#if c.can.includes('continue')}<div class="acts"><button class="primary" data-room-go disabled={busy} onclick={() => void go()}>{says.button}</button></div>{/if}
  {#if no}<p class="rm-no" role="alert">{no}</p>{/if}
</div>

<style>
  .rm-card { --ring: var(--bg-2); } .rm-card:focus { outline: none; } .rm-card:focus-visible { box-shadow: 0 0 0 2px rgb(var(--accent-rgb) / .6); }
  .rm-whose { min-width: 0; overflow-wrap: anywhere; }
  /* (a long name takes a second line by itself, and does not send "open" there) */
  @media (min-width: 600px) { .rm-card > .who.who { flex-wrap: nowrap; } .who > button { flex: none; } }
  .rm-at { flex: none; padding: 0 7px; border-radius: 999px; border: 1px solid var(--line-2); font-size: 11.5px; line-height: 18px; color: var(--fg-2); }
  .rm-card p { margin: 0; overflow-wrap: anywhere; }
  .rm-t { font-size: 13.5px; font-weight: 600; line-height: 19px; }
  .rm-u { font-size: 13px; color: var(--fg-2); }
  .rm-a { font-size: 12.5px; line-height: 1.45; color: var(--fg-3); display: -webkit-box; -webkit-line-clamp: 2; line-clamp: 2; -webkit-box-orient: vertical; overflow: hidden; }
  .rm-card .acts > button { max-width: 100%; height: auto; min-height: 34px; padding-block: 5px; white-space: normal; overflow-wrap: anywhere; }
  .rm-no { font-size: 12.5px; line-height: 1.45; color: var(--bad-text); }
</style>
