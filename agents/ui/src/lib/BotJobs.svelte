<!-- "Jobs" of a bot's "Work": the jobs by the clock the bot set itself or the owner set for it, a line each — the name; the schedule in words or
     "once", who set it, what came of its last run; when it runs next by the owner's clock, or why it does not (off, fired, over its term, later
     than the 60 days the service looks ahead — "never" is never said: the service takes no schedule that never fires). A press opens the job's
     card in place, under its line (BotJobCard.svelte); "＋ Job" — the owner's own job for the bot (BotJobForm.svelte). Under the head: the
     owner's zone (the times are on its clock), the switch "set jobs for itself" when the owner turned it off; at the end how many more the bot
     may set itself. Only with a service that names `bot_jobs` and a workspace whose agent knows the runs of the jobs (or is not known yet); read
     while shown and at the hub's word (jobsState.svelte.ts) — no timer asks the service. -->
<script lang="ts">
  import { untrack, tick as rendered } from 'svelte';
  import { data } from './state.svelte';
  import type { Bot } from './api';
  import { jobs } from './jobsState.svelte';
  import { nextWords, idleWords, cronWords, stateWords, toneOf, wallOf, type Job } from './botJobs';
  import { jobsOn, levelOf } from './botJobsLite';
  import { t } from './i18n';
  import Icon from './Icon.svelte';
  import BotJobCard from './BotJobCard.svelte';
  import BotJobForm from './BotJobForm.svelte';
  let { bot }: { bot: Bot } = $props();
  // (everything is read before the conditions: Svelte 5.57 keeps what a derived value's last run read)
  const level = $derived(levelOf(data.project(bot.workspace), 'bot_jobs'));
  const on = $derived.by(() => { const k = data.knows('bot_jobs'); const l = level; return jobsOn(k, l); });
  /** the agent says how a run's turn ended — or is not known: an older one leaves a run "delivered" */
  const ends = $derived((levelOf(data.project(bot.workspace), 'bot_inbox_ends') ?? 1) >= 1);
  // (by the bot's id alone: its record is a new object at every read of the list, which is no reason to read the jobs)
  const botId = $derived(bot.id);
  $effect(() => { const id = botId; if (!on) return; return jobs.watch(id); });
  const slot = $derived(on ? jobs.lists[bot.id] ?? null : null);
  const list = $derived(slot?.value ?? null);
  // (a list with no zone of the owner — or one this browser does not know — is on the service's own clock: its table of offsets comes with
  // the routines, read once an hour at most; until then the offset the list says now)
  $effect(() => { const l = list; if (l && (!l.zone || !wallOf(Date.now(), l.zone))) untrack(() => void jobs.loadZone()); });
  // the words "in 40 min" move with the time: a tick of this view's own, half a minute — nothing is asked of the service by it
  let tick = $state(Date.now());
  $effect(() => { if (!on) return; const i = setInterval(() => (tick = Date.now()), 30_000); return () => clearInterval(i); });
  const now = $derived(tick + (list?.skew ?? 0));
  /** the job whose card is open; the job being edited, or a new one */
  let open = $state<number | null>(null);
  let editing = $state<number | 'new' | null>(null);
  /** the form open was changed (BotJobForm.svelte): a press that would drop it asks first — "no" keeps it (as the app's other drafts,
   * sections/Routines.svelte `discard`) */
  let dirty = $state(false);
  const keep = () => dirty && !window.confirm(t(editing === 'new' ? 'bj.dropNew' : 'bj.dropEdit'));
  function toggle(id: number) {
    // (a press on a line closes the edit open — this job's or another's; a new one stays open next to the card)
    if (editing != null && editing !== 'new' && keep()) return;
    if (open === id) { open = null; if (editing === id) editing = null; } else { open = id; if (editing !== 'new') editing = null; }
  }
  function edit(id: number) { if (keep()) return; editing = id; }
  function startNew() { if (keep()) return; editing = 'new'; open = null; }
  let blockEl = $state<HTMLElement | null>(null);
  // ---- where the keyboard's focus goes when the press it was on is gone (as BotItemCard.svelte and BotWork.svelte `back` do): the form's first
  // field when it opens (BotJobForm.svelte), the button that opened it after "Cancel", the line of the job after "Save", the next line — or the
  // head of the block — after "Delete"; never when the owner is somewhere else already
  const lost = () => !document.activeElement || document.activeElement === document.body;
  const focusSoon = (el: () => HTMLElement | null | undefined) => void rendered().then(() => { if (lost()) el()?.focus(); });
  const rowEl = (id: number) => blockEl?.querySelector<HTMLElement>(`[data-job-row="${id}"]`);
  /** the line the focus goes to once it is there: a new job's comes with the list read again */
  let focusRow = $state<number | null>(null);
  $effect(() => { const id = focusRow; const l = list; if (id == null || !l?.jobs.some(j => j.id === id)) return; untrack(() => { focusRow = null; focusSoon(() => rowEl(id)); }); });
  function cancel() { const was = editing; editing = null; focusSoon(() => blockEl?.querySelector<HTMLElement>(was === 'new' ? '[data-job-new]' : `[data-job-card="${was}"] [data-job-edit]`)); }
  function removed(id: number) { const l = list?.jobs ?? []; const next = l[l.findIndex(j => j.id === id) + 1]?.id; open = null; editing = null; focusSoon(() => (next != null ? rowEl(next) : null) ?? blockEl?.querySelector<HTMLElement>('.jh h4')); }
  /** what the line of a job says at its right: when it runs next, or why it does not */
  const rightOf = (j: Job) => (j.next != null && j.enabled && !j.done ? nextWords(j, list!, now, jobs.zone) : idleWords(j));
  const stateOf = (j: Job) => (!j.enabled ? 'off' : j.done ? (j.last?.status === 'expired' ? 'expired' : 'fired') : j.next != null ? 'next' : j.schedule ? 'later' : 'none');
  const whatOf = (j: Job) => (j.schedule ? cronWords(j.form, j.schedule) : t('bj.once'));
  const lastOf = (j: Job) => (j.last ? stateWords(j.last.status, j.last.turn, ends) : t('bj.never'));
  /** the owner's clock the times are on: the zone the service names, else the service's own clock */
  const zoneLine = $derived(list?.zone ? t('bj.zone', { zone: list.zone }) : t('bj.zoneServer'));
  function saved(id: number) { editing = null; open = id; focusRow = id; }
</script>

{#if on}
  <div class="wsec" data-work-jobs bind:this={blockEl}>
    <div class="jh">
      <h4 tabindex="-1">{t('bj.title')}{#if list?.jobs.length}<span class="hn">{' · '}{list.jobs.length}</span>{/if}</h4>
      {#if list && editing !== 'new'}<button type="button" class="xs ghost jnew" data-job-new onclick={startNew}><Icon name="plus" size="s" /> {t('bj.new')}</button>{/if}
    </div>
    {#if slot?.err}<p class="wline" role="status" data-jobs-failed>{t('bj.failed', { why: slot.err })}</p>{/if}
    {#if !list}
      {#if !slot?.err}<p class="hint" role="status">{t('common.loading')}</p>{/if}
    {:else}
      <p class="hint" data-jobs-zone={list.zone ?? ''}>{zoneLine}</p>
      {#if list.allowed === false}<p class="hint warn" data-jobs-off>{t('bj.offSwitch')}</p>{/if}
      {#if editing === 'new'}<BotJobForm {bot} {list} job={null} onclose={cancel} {saved} bind:dirty />{/if}
      {#if !list.jobs.length && editing !== 'new'}<p class="hint" data-jobs-none>{t('bj.none')}</p>{/if}
      {#if list.jobs.length}
        <ul class="jrows">
          {#each list.jobs as j (j.id)}
            {@const right = rightOf(j)}
            {@const tone = j.last ? toneOf(j.last.status, ends ? j.last.turn : null) : ''}
            <li class="jli" class:open={open === j.id}>
              <button type="button" class="jrow" aria-expanded={open === j.id} data-job-row={j.id} data-job-state={stateOf(j)} data-job-by={j.madeBy} title={`${j.name} · ${right}`} onclick={() => toggle(j.id)}>
                <Icon name={j.schedule ? 'repeat' : 'calendar'} size="s" />
                <span class="jn">{j.name}</span>
                <span class="jw" class:idle={j.next == null || !j.enabled || j.done} data-job-right>{right}</span>
                <span class="jd"><span class="jwhat">{whatOf(j)}</span>{' · '}<span>{t(j.madeBy === 'bot' ? 'bj.byBot' : 'bj.byYou')}</span>{' · '}<span class="jlast {tone}" data-job-last={j.last?.status ?? ''}>{lastOf(j)}</span></span>
              </button>
              {#if open === j.id}<BotJobCard {bot} {list} job={j} {ends} {now} editing={editing === j.id} onedit={() => edit(j.id)} oncancel={cancel} {saved} onremoved={() => removed(j.id)} bind:dirty />{/if}
            </li>
          {/each}
        </ul>
      {/if}
      {#if list.left != null}<p class="hint" data-jobs-left={list.left}>{t('bj.left', { left: list.left, bot: list.limits.bot, ws: list.limits.workspace })}</p>{/if}
    {/if}
  </div>
{/if}

<style>
  .wsec { display: flex; flex-direction: column; gap: 6px; min-width: 0; border-top: 1px solid var(--line-1); padding-top: 10px; }
  .jh { display: flex; align-items: center; gap: 8px; min-width: 0; }
  .jh h4 { flex: 1 1 auto; margin: 0; min-width: 0; font-size: 12.5px; font-weight: 600; color: var(--fg-1); overflow-wrap: anywhere; }
  .jh h4:focus { outline: none; }
  .jnew { flex: none; }
  .hn { font-weight: 400; color: var(--fg-3); }
  .hint { margin: 0; font-size: 12px; line-height: 1.45; color: var(--fg-3); overflow-wrap: anywhere; }
  .hint.warn { color: var(--warn-text, var(--warn)); }
  .wline { margin: 0; padding: 6px 9px; border-radius: var(--r-1); background: var(--warn-soft); color: var(--fg-1); font-size: 12px; line-height: 1.45; overflow-wrap: anywhere; }
  .jrows { list-style: none; margin: 0; padding: 0; display: flex; flex-direction: column; gap: 1px; min-width: 0; }
  .jli { display: flex; flex-direction: column; min-width: 0; border-radius: var(--r-1); }
  .jli.open { background: var(--bg-2); box-shadow: inset 0 0 0 1px var(--line-1); }
  /* a job in two lines: the name (cut) and when at its right (whole); what, who and the last run under them (cut) */
  .jrow { display: flex; flex-wrap: wrap; align-items: center; justify-content: flex-start; gap: 1px 7px; width: 100%; height: auto; min-height: 28px; padding: 4px 6px; border: 0; border-radius: var(--r-1); background: transparent; color: var(--fg-2); font-size: 12.5px; text-align: left; white-space: normal; }
  .jrow:hover { background: var(--bg-3); }
  .jrow > :global(svg) { flex: none; color: var(--fg-3); }
  .jn { flex: 1 1 0; min-width: 0; overflow: hidden; text-overflow: ellipsis; white-space: nowrap; color: var(--fg-1); }
  .jw { flex: none; max-width: 60%; overflow: hidden; text-overflow: ellipsis; white-space: nowrap; font-size: 12px; color: var(--fg-1); }
  .jw.idle { color: var(--fg-3); }
  .jd { flex: 1 0 100%; min-width: 0; padding-left: 21px; overflow: hidden; text-overflow: ellipsis; white-space: nowrap; font-size: 12px; color: var(--fg-3); }
  .jlast.ok { color: var(--ok); } .jlast.warn { color: var(--warn-text, var(--warn)); } .jlast.bad { color: var(--bad); }
  @media (any-pointer: coarse), (max-width: 599px) { .jrow { min-height: 44px; font-size: 13.5px; } .jnew { min-height: 44px; } }
</style>
