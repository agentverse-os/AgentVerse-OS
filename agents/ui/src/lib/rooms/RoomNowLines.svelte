<!-- Who is at work, a line for each with his ■. More than three are one line, and a press on it opens a small window with all of them. With the keyboard open and
     under the fold of a Fold half open one line stands in place of two and more: both forms are in the page, and the styles hide one of them. A press on the words
     opens what the bot does right now; a bot who has no chat here yet has none. -->
<script lang="ts">
  import Icon from '../Icon.svelte';
  import { holdPresses } from '../flowsLite';
  import { t } from '../i18n';
  import { rooms } from '../rooms.svelte';
  import type { RoomTurn } from '../roomsLite';
  import type { OpenRoom } from './open.svelte';
  import { manySay, turnSays } from './say';
  let { r, ontrace }: { r: OpenRoom; ontrace: (bot: string) => void } = $props();
  const list = $derived(r.turns), ws = $derived(r.shown?.workspace ?? '');
  /** (who stands in line may stand there for two who think in other rooms: the list of the rooms says that somebody does) */
  const others = $derived(rooms.of(ws).some((x) => x.id !== r.id && x.state === 'working'));
  let open = $state(false), root = $state<HTMLElement | null>(null);
  // the clocks go on by themselves, and only while there is one
  let beat = $state(0); const ticks = $derived(list.some((x) => x.state === 'thinks' && x.since > 0));
  $effect(() => { if (!ticks) return; const h = setInterval(() => { beat++; }, 1000); return () => clearInterval(h); });
  const now = $derived.by(() => { void beat; void r.live; return r.now; });
  $effect(() => { if (list.length < 2) open = false; });
  // (a line that goes puts another one, with the ■ of another bot, under the finger that was at it: for half a second nothing is pressed here)
  let there: string[] = []; $effect(() => { const now_ = list.map((x) => x.bot); if (there.some((x) => !now_.includes(x))) holdPresses(); there = now_; });
  const stopping = $derived(list.length > 0 && list.every((x) => x.state === 'stopping'));
  function away(e: PointerEvent) { if (open && !root?.contains(e.target as Node)) open = false; }
  function key(e: KeyboardEvent) { if (open && e.key === 'Escape' && !e.defaultPrevented) { e.preventDefault(); open = false; } }
</script>

<svelte:window onpointerdown={away} onkeydown={key} />

{#snippet stop(bot: string, off: boolean, words: string)}<button class="danger rn-stop" disabled={off} aria-label={words} title={words} data-stop={bot || 'all'} onclick={() => void r.stop(bot)}><Icon name="square" size="s" /></button>{/snippet}
{#snippet line(x: RoomTurn)}
  {@const b = r.bot(x.bot)}
  {@const says = turnSays(x, b.name, ws, now, list, others)}
  <div class="rn" data-turn={x.bot} data-turn-state={x.state} data-turn-why={x.why || undefined}><span class="dot {says.dot}"></span>{#if b.chat}<button class="ghost rn-t" title={t('rm.trace')} onclick={() => { open = false; ontrace(x.bot); }}><span>{says.words}</span></button>{:else}<span class="rn-t"><span>{says.words}</span></span>{/if}{@render stop(x.bot, x.state === 'stopping', t('rm.stopOne', { bot: b.name }))}</div>
{/snippet}
{#snippet many()}
  <div class="rn" data-many={list.length}><span class="dot" class:working={list.some((x) => turnSays(x, '', ws, now).dot === 'working')}></span><button class="ghost rn-t" aria-haspopup="dialog" aria-expanded={open} onclick={() => (open = !open)}><span>{manySay(list, ws)}</span><Icon name="chevronRight" size="s" /></button>{@render stop('', stopping, t('rm.stopAll'))}</div>
{/snippet}

{#if list.length}
  <div class="room-work" bind:this={root} role="group" aria-label={t('rm.now')}>
    <div class="room-now">{#if list.length > 3}{@render many()}{:else}{#each list as x (x.bot)}{@render line(x)}{/each}{/if}</div>
    <div class="room-now short">{#if list.length > 1}{@render many()}{:else}{@render line(list[0])}{/if}</div>
    {#if open}<div class="rn-all" role="dialog" aria-label={t('rm.now')} tabindex="-1">{#each list as x (x.bot)}{@render line(x)}{/each}</div>{/if}
  </div>
{/if}
