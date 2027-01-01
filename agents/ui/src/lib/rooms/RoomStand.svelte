<!-- The room stands until the owner presses or writes: why, what did not go, and one button. The same words are in the card of "Inbox" (rooms.svelte.ts `standSays`). -->
<script lang="ts">
  import { t } from '../i18n';
  import type { standSays } from '../rooms.svelte';
  import type { OpenRoom } from './open.svelte';
  let { r, says }: { r: OpenRoom; /** RoomFeed.svelte has them: the button over the feed names the card while it stands below */ says: ReturnType<typeof standSays> } = $props();
</script>

<section class="room-card" data-room-stand={r.live?.request?.why} aria-busy={r.going ? 'true' : undefined}>
  <b>{says.title}</b>
  {#if says.under}<span>{says.under}</span>{/if}
  {#each says.asks as a, i (i)}<span class="rc-ask">{a}</span>{/each}
  <div class="rc-go"><button class="primary" disabled={!!r.going} onclick={() => void r.goOn()}>{says.button}</button><small>{t('rm.s.or')}</small></div>
</section>
