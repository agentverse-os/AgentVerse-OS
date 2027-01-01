<!-- The divider "begun anew · 14:20" in the feed: what is above it the bots do not remember. Of another day it says the day too. Whatever stands for a line carries
     its number, `data-n`: the feed finds its place by it. (Without the part nothing is drawn: a service put back to one from before gives the bots what is above
     again) -->
<script lang="ts">
  import { fmt, t } from '../i18n';
  import type { NoteLine } from '../roomsLite';
  import { edits } from './edit.svelte';
  import { dayOf, dayWords } from './say';
  let { l }: { l: NoteLine } = $props();
  const now = Date.now() / 1000, at = $derived(fmt.time(new Date(l.at * 1000))), time = $derived(dayOf(l.at) === dayOf(now) ? at : `${dayWords(l.at, now)}, ${at}`);
</script>

{#if edits()}<div class="room-anew" role="separator" data-n={l.n} data-anew><span>{t('rm.n.anew', { time })}</span><small>{t('rm.n.anewUnder')}</small></div>{/if}
