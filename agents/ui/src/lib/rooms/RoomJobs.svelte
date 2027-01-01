<!-- "Schedule" over the room: the list of what it sends itself, or one of them (RoomJob.svelte) — by the page it is, `at`. It lies there as "What the bot read and
     did" does: the whole of the room on a phone, 720 px at the right on a computer. "‹", Escape and Back of the phone lead from a job to the list it was opened
     from, from the list to the room; a press beside it leads to the room at once. With nothing in the schedule the form of the first message stands in the place
     of the list. What is over stands behind what is not, the newest first. -->
<script lang="ts">
  import { onDestroy, onMount, tick, untrack } from 'svelte';
  import Icon from '../Icon.svelte';
  import { t } from '../i18n';
  import { ui } from '../state.svelte';
  import { toast } from '../toast.svelte';
  import { roomRefusal, type RoomJob as Job } from '../roomsLite';
  import RoomJob from './RoomJob.svelte';
  import RoomJobsLimit from './RoomJobsLimit.svelte';
  import { scheduleOf } from './jobs.svelte';
  import { foreignZone } from '../when';
  import { clockOf, rowSays, small, stuckSays, whenSays } from './jobsSay';
  import type { OpenRoom } from './open.svelte';
  let { r, at, go, onclose, onfeed }: { r: OpenRoom; /** `jobs`, `job:new`, `job:<id>` */ at: string; /** another page of these; '' — the room */ go: (at: string) => void; onclose: () => void; /** a press has led from here to a line of the feed */ onfeed: () => void } = $props();
  const uid = $props.id(), job = $derived(at === 'jobs' ? null : at === 'job:new' ? 'new' : Number(at.slice(4))), name = (id: string) => r.bot(id).name;
  // svelte-ignore state_referenced_locally (another room is another view)
  const s = scheduleOf(r.id); s.why = (e) => roomRefusal(e, name);
  let box = $state<HTMLElement | null>(null), head = $state<HTMLElement | null>(null), list = $state<HTMLElement | null>(null), ticks = $state(0);
  /** the clock of the list goes on while its page is open: the next starts move with it */
  const clock = $derived.by(() => { void ticks; return clockOf(s.list, r.now); });
  const empty = $derived(!!s.list && !s.list.jobs.length), one = $derived(s.one(job)), room = $derived(r.shown), zone = $derived(foreignZone(clock)), past = $derived(s.jobs.filter((j) => j.done).reverse()), begun = $derived(s.unsaved('new'));
  /** what was read last does not know what he opens — a bot has set it a moment ago —, or knows of nothing at all: that is not said before it is read again */
  const waits = $derived(!s.list || (!s.fresh && (job === null ? empty : job !== 'new' && !one)));
  const title = $derived(job === null ? t('rm.j.title') : one?.made_by === 'bot' ? one.name : t('rm.j.one')), under = $derived([one?.made_by === 'bot' ? t('rm.j.ofBot', { bot: name(one.bot) }) : '', room?.name ?? ''].filter(Boolean).join(' · '));

  onMount(() => { const out = s.mount(), on = setInterval(() => { ticks++; }, 15_000); return () => { out(); clearInterval(on); }; });
  $effect(() => { s.look(typeof job === 'number' ? job : null); return () => s.look(null); });
  // (what was pressed has gone with its page: the keyboard goes on from the head of the next one — from the job he comes back from, or has just set, which stands in sight)
  let was: typeof job | undefined;
  $effect(() => { const now = job; untrack(() => { const from = was; was = now; void tick().then(() => { const id = from === 'new' ? s.added : from, back = now === null && id ? list?.querySelector<HTMLElement>(`[data-job="${id}"]`) : null; if (back) { back.scrollIntoView({ block: 'nearest' }); if (!ui.coarse) back.focus({ preventScroll: true }); } else if (!box?.contains(document.activeElement)) head?.focus({ preventScroll: true }); }); }); });
  let here = true; onDestroy(() => { here = false; });
  /** (refused: its card says so; he has left the page meanwhile — he is told which one it was, and that it is as before) */
  async function flip(j: Job) { const on = !j.enabled, no = await s.turn(j.id, on); if (no && !here && s.stuck[j.id]?.on === on) toast(t(on ? 'rm.j.leftOff' : 'rm.j.leftOn', { name: j.name, why: small(no) }), 'bad'); }
</script>

{#snippet turns(j: Job)}<button class="switch" class:on={j.enabled} role="switch" aria-checked={j.enabled} aria-label="{t('rm.j.on')}: {j.name}" data-job-on={j.id} onclick={() => void flip(j)}></button>{/snippet}
{#snippet card(j: Job)}
  {@const says = rowSays(j, clock, room, name)}
  <div class="rj" class:off={!j.enabled || j.done} data-made={j.made_by}>
    <button class="ghost rj-t" data-job={j.id} onclick={() => go(`job:${j.id}`)}><b>{j.name}</b><span>{whenSays(j, clock)}</span>{#if says.who}<small>{says.who}</small>{/if}{#if says.warn}<small class="warn">{says.warn}</small>{/if}{#if s.unsaved(j.id)}<small class="warn" data-job-unsaved>{t('rm.m.unsaved')}</small>{/if}{#if s.stuck[j.id]}<small class="warn" role="alert" data-job-stuck>{stuckSays(s.stuck[j.id])}</small>{/if}</button>
    {#if !j.done}{@render turns(j)}{/if}
  </div>
{/snippet}

<div class="rt-beside" role="presentation" onclick={() => go('')}></div>
<div class="room-trace" bind:this={box} role="dialog" aria-modal="false" aria-labelledby="{uid}-h" tabindex="-1" data-room-jobs={at}>
  <div class="top rt-head"><button class="icon ghost" bind:this={head} data-close aria-label={t('common.close')} title={t('common.close')} onclick={onclose}><Icon name="chevronLeft" /></button>
    <div class="rt-name"><h2 id="{uid}-h" {title}>{title}</h2><span>{under}</span></div>
    {#if job === null && !empty}<button class="icon sm ghost" data-job-new aria-label="{t('rm.j.new')}{begun ? `, ${t('rm.j.begun')}` : ''}" title="{t('rm.j.new')}{begun ? `, ${t('rm.j.begun')}` : ''}" onclick={() => go('job:new')}><Icon name="plus" />{#if begun}<i class="rj-dot" data-job-begun></i>{/if}</button>{/if}
    {#if one && !one.done}{@render turns(one)}{/if}</div>
  {#if waits}
    <div class="rj-list">{#if s.error}<p role="alert">{t('rm.j.unread', { why: s.error })}</p><span><button class="sm" onclick={() => void s.read()}>{t('rm.u.again')}</button></span>{:else}<p class="rs-hint" role="status">{t('common.loading')}</p>{/if}</div>
  {:else if typeof job === 'number' && !one}
    <div class="empty rt-no" data-job-gone={job}><span class="ic"><Icon name="clock" size="l" /></span><b>{t('rm.r.gone_job')}</b></div>
  {:else if job !== null || empty}{#key job}<RoomJob {r} {s} id={job ?? 'new'} {clock} first={job === null} onclose={(id) => { if (job === id) onclose(); }} onroom={() => go('')} {onfeed} />{/key}
  {:else}
    <div class="rj-list" bind:this={list}>
      {#if s.error}<div class="load-warning room-old" role="alert"><span>{t('rm.j.unread', { why: s.error })}</span><button class="sm" onclick={() => void s.read()}>{t('rm.u.again')}</button></div>{/if}
      {#each s.jobs.filter((j) => !j.done) as j (j.id)}{@render card(j)}{/each}
      {#if zone}<p class="rs-hint" data-jobs-zone>{t('fl.f.zone', { zone })}</p>{/if}
      <p class="rs-hint">{t('rm.j.cost')}</p>
      <RoomJobsLimit {r} />
      {#if past.length}<h3 class="rj-past">{t('rm.j.past')}</h3>{#each past as j (j.id)}{@render card(j)}{/each}{/if}
    </div>
  {/if}
</div>
