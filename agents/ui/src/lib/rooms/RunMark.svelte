<!-- Under a message of the owner's the clock has sent, in the place of "to everyone": "by the schedule · every day at 09:00", of one that goes once its moment; one
     he has run by hand says so. A press opens the job. -->
<script lang="ts">
  import Icon from '../Icon.svelte';
  import { t } from '../i18n';
  import type { RunOf } from '../roomsLite';
  import { dated } from '../when';
  import { hasJobs } from './jobs.svelte';
  import { byHand, feedWords, wallHere } from './jobsSay';
  let { job, onjob }: { job: RunOf; onjob: (id: number) => void } = $props();
</script>

{#if hasJobs()}<small><button class="ghost rl-mark" data-run-of={job.id} onclick={() => onjob(job.id)}><Icon name="clock" size="s" />{t(byHand(job.due) ? 'rm.j.markHand' : 'rm.j.mark', { when: job.cron ? feedWords(job.cron) : dated(job.due, wallHere(Date.now() / 1000)) }).replace(/[\s·]+$/, '')}</button></small>{/if}
