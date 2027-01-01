<!-- The faces of a room: up to three in a row, each over the one before by 8 px with a ring of the colour they stand on (`--ring`), then "+3". `tile` — the same
     faces in the square of one portrait: so the names of the rooms and of the bots stand under one another in the list of the section "Bots". It stands in the list,
     in "Inbox" and in the head of a room: its styles are its own. -->
<script lang="ts">
  import BotAvatar from './BotAvatar.svelte';
  let { bots, size = 24, tile = false }: { bots: { avatar: string; name: string }[]; size?: number; tile?: boolean } = $props();
  const shown = $derived(bots.slice(0, 3)), rest = $derived(bots.length - shown.length);
  /** in a square of 40 px: two over each other from corner to corner, three as a triangle, more — four corners, the last one is their number */
  const face = $derived(!tile ? size : bots.length > 3 ? 19 : bots.length === 3 ? 21 : bots.length === 2 ? 25 : 34);
</script>

<span class="rm-faces" class:tile data-n={tile ? Math.min(4, bots.length) : undefined} style="--f: {face}px" title={bots.map((b) => b.name).join(', ')} aria-hidden="true">{#each shown as b, i (i)}<span class="f"><BotAvatar avatar={b.avatar} size={face} compact /></span>{/each}{#if tile && !bots.length}<span class="f"><BotAvatar avatar="" size={face} compact /></span>{/if}{#if rest > 0}<span class="n">+{rest}</span>{/if}</span>

<style>
  .rm-faces { flex: none; display: inline-flex; align-items: center; line-height: 0; }
  .f { flex: none; width: var(--f); height: var(--f); border-radius: 30%; background: var(--ring, var(--bg-1)); }
  .f + .f { margin-left: -8px; box-shadow: 0 0 0 2px var(--ring, var(--bg-1)); }
  .n { margin-left: 5px; font-size: 11.5px; line-height: 1; font-weight: 600; color: var(--fg-3); }
  .tile { position: relative; width: 40px; height: 40px; }
  .tile > * { position: absolute; margin: 0 !important; }
  .tile > .f { box-shadow: 0 0 0 1.5px var(--ring, var(--bg-1)); }
  .tile > .f:first-child { left: 0; top: 0; }
  .tile:is([data-n='0'], [data-n='1']) > .f { left: 3px; top: 3px; }
  .tile[data-n='2'] > .f:nth-child(2) { right: 0; bottom: 0; }
  .tile[data-n='3'] > .f:first-child { left: 9.5px; }
  .tile[data-n='3'] > .f:nth-child(2) { left: 0; bottom: 0; } .tile[data-n='3'] > .f:nth-child(3) { right: 0; bottom: 0; }
  .tile[data-n='4'] > .f:nth-child(2) { right: 0; top: 0; } .tile[data-n='4'] > .f:nth-child(3) { left: 0; bottom: 0; }
  .tile > .n { right: 0; bottom: 0; width: 19px; height: 19px; display: grid; place-items: center; font-size: 11px; }
</style>
