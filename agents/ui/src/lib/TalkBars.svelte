<!-- Five bars that move with the voice of whoever speaks (talk.css); still while nobody can be heard. -->
<script lang="ts">
  let { mode, level }: { mode: 'hear' | 'speak' | 'mute' | 'still'; level: number } = $props();
  // the middle ones are higher: one number for all would look like a block that blinks
  const SHAPE = [.55, .85, 1, .8, .5];
</script>
<span class="tk-bars {mode}" aria-hidden="true">{#each SHAPE as k, i (i)}<i style="transform: scaleY({(mode === 'mute' || mode === 'still' ? .16 : Math.max(.16, Math.min(1, level * k * 1.4))).toFixed(2)})"></i>{/each}</span>
