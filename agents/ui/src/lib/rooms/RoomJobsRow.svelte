<!-- The row "Schedule" of the panel: how many schedules are on, when the first of them runs; a press opens the list. What the room's live part does not say the
     list does, read anew whenever another number of them is on: by whose clock the time is (until it is there it is this device's), and whether nothing is on
     because all of it is switched off. -->
<script lang="ts">
  import Icon from '../Icon.svelte';
  import { t } from '../i18n';
  import { day } from '../when';
  import { hasJobs, scheduleOf } from './jobs.svelte';
  import { clockOf } from './jobsSay';
  import type { OpenRoom } from './open.svelte';
  let { r, onopen }: { r: OpenRoom; onopen: () => void } = $props();
  const jobs = $derived(hasJobs() ? r.live?.jobs ?? null : null), s = $derived(scheduleOf(r.id));
  let asked = ''; $effect(() => { const of = jobs ? `${r.id} ${jobs.on}` : ''; if (of && asked !== of) { asked = of; void s.read(); } });
  const says = $derived(!jobs ? '' : jobs.next ? t('rm.j.row', { n: jobs.on, when: day(jobs.next, clockOf(s.list, r.now)) }) : jobs.on ? t(jobs.held === jobs.on ? 'rm.j.rowHeld' : 'rm.j.rowWaits', { n: jobs.on }) : t(s.jobs.some((j) => !j.done) ? 'rm.j.off' : 'rm.m.none'));
</script>

{#if jobs}<button class="ghost rs-row" data-jobs onclick={onopen}><span>{t('rm.j.title')}</span><b class="go">{says}<Icon name="chevronRight" size="s" /></b></button>{/if}
