<!-- What the clock has done, as a line of the feed: a run of what a bot has set (kind `job`), a run nobody had anything to say to — grey, those after it are folded
     into it —, the note that a bot has set something. A press opens the job; what a bot has set wakes no stopped workspace while it is his own, and the note says
     so and leads to the same place. -->
<script lang="ts">
  import Icon from '../Icon.svelte';
  import { t, tn } from '../i18n';
  import type { RoomLine } from '../roomsLite';
  import { dated } from '../when';
  import { hasJobs, scheduleOf } from './jobs.svelte';
  import { byHand, feedWords, timeIn, wallHere } from './jobsSay';
  import type { OpenRoom } from './open.svelte';
  let { l, r, onjob }: { l: RoomLine; r: OpenRoom; onjob: (id: number) => void } = $props();
  const job = $derived(l.kind === 'answer' ? null : l.job), asleep = $derived(l.kind === 'note' && !!job && !!r.live?.jobs.asleep.includes(job.id));
  const says = $derived.by((): string => {
    if (l.kind === 'answer' || !l.job) return ''; const c = wallHere(r.now);
    if (l.kind === 'note') { const when = l.job.cron ? feedWords(l.job.cron, scheduleOf(r.id).one(l.job.id)?.next, c) : l.job.at ? t('rm.j.once', { at: dated(l.job.at, c) }) : '', words = t('rm.n.job', { bot: r.bot(l.bot).name, name: l.job.name, when }).replace(/,\s*$/, ''); return asleep ? `${words}. ${t('rm.n.jobAsleep')}.` : words; }
    const q = l.quiet; if (!q) return t(byHand(l.job.due) ? 'rm.j.markBotHand' : 'rm.j.markBot', { name: l.job.name, time: timeIn(l.job.due, l.at, c) });
    return q.times > 1 ? tn('rm.j.folded', q.times, { name: l.job.name, time: timeIn(q.last, l.at, c) }) : t('rm.j.foldedOnce', { name: l.job.name, time: timeIn(q.last, l.at, c) });
  });
  const go = () => { if (job) onjob(job.id); }, keys = (e: KeyboardEvent) => { if (e.key === 'Enter' || e.key === ' ') { e.preventDefault(); go(); } };
</script>

<!-- (words that are pressed and flow on into a link: a button would be a box among them) -->
{#if hasJobs() && job}<div class="rl-note run" data-n={l.n} data-run-of={job.id} data-run-line={l.kind === 'note' ? 'set' : l.kind !== 'answer' && l.quiet ? 'quiet' : 'run'} data-note={l.kind === 'note' ? l.code : undefined} data-bot={l.bot || undefined}><Icon name="clock" size="s" /><span><span class="rl-run" role="button" tabindex="0" onclick={go} onkeydown={keys}>{says}</span>{#if asleep}{' '}<button class="link" data-run-wake onclick={go}>{t('rm.n.jobWake')}</button>{/if}</span></div>{/if}
