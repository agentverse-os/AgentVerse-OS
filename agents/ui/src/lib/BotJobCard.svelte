<!-- The card of a bot's job, open in place under its line in "Jobs": its text; its schedule in words and as written, or its term with the zone —
     a term is kept as a moment, so a change of the owner's zone moves its time on the clock; when it runs next; where it runs and where the
     result of a run goes; who set it; the switch; "Run now" — a term that has come runs the term, one ahead is a run on trial and stays (said
     next to the button) —, "Edit" (the form in its place: BotJobForm.svelte), "Delete" after a confirmation; the history of its runs — what came
     of each: delivered, skipped and why, waits and why, failed; how its turn ended (with an agent that says it), the start of the answer in one
     line as plain text, what became of its line to the channels. Read when open and at the hub's word. -->
<script lang="ts">
  import { untrack } from 'svelte';
  import { data, msg } from './state.svelte';
  import { roomName, wantRoom } from './roomPlace';
  import type { Bot } from './api';
  import { jobs, runsKey } from './jobsState.svelte';
  import { jobsApi, runOf, nextWords, idleWords, cronWords, stateWords, classWords, lineWords, howWords, toneOf, wallIn, wallWords, wallShort, runRefusal, type Job, type JobsList } from './botJobs';
  import { t } from './i18n';
  import Icon from './Icon.svelte';
  import BotJobForm from './BotJobForm.svelte';
  let { bot, list, job, ends, now, editing, onedit, oncancel, saved, onremoved, dirty = $bindable(false) }: { bot: Bot; list: JobsList; job: Job; ends: boolean; now: number; editing: boolean;
    onedit: () => void; oncancel: () => void; saved: (id: number) => void; onremoved: () => void; dirty?: boolean } = $props();
  const botId = $derived(bot.id);
  const jobId = $derived(job.id);
  $effect(() => { const b = botId; const j = jobId; return jobs.watchRuns(b, j); });
  const rs = $derived(jobs.runs[runsKey(bot.id, job.id)] ?? null);
  /** the runs shown: the last 10, all of them on a press */
  let all = $state(false);
  const runs = $derived(rs?.value ? (all ? rs.value : rs.value.slice(0, 10)) : []);
  let busy = $state<'' | 'run' | 'remove' | 'enabled'>('');
  /** what came of a press here: "Run now", the switch, "Delete" */
  let said = $state<{ text: string; bad: boolean } | null>(null);
  // (every time here is on the clock of the list — the owner's zone, or the service's own clock when none is set: botJobs.ts `wallIn`)
  const today = $derived(wallIn(list, now, jobs.zone));
  /** a moment on the owner's clock in words ("today at 9:00") */
  const wallAt = (ms: number | null) => { if (ms == null) return ''; const w = wallIn(list, ms, jobs.zone); return w ? wallWords(w, today) : ''; };
  /** …a run's, in short: today — the time, another day — the date and the time */
  const runAt = (ms: number | null) => { if (ms == null) return ''; const w = wallIn(list, ms, jobs.zone); return w ? wallShort(w, today) : ''; };
  // (set in a room, it runs there: by the name the room has now, else by the one the service has given)
  $effect(() => { const room = job.room; if (room) untrack(() => void wantRoom(room)); });
  const where = $derived.by(() => {
    if (job.room) { const room = roomName(job.room) || job.roomName; return room ? t('rm.taskAt', { room }) : t('rm.kind'); }
    const c = job.chat; if (!c || c === bot.chat_session) return t('bj.where.common');
    const s = data.project(bot.workspace)?.sessions.find(x => x.id === c);
    return t('bj.where.conv', { title: s ? s.label || s.title || c.slice(0, 8) : c.slice(0, 8) });
  });
  const nextLine = $derived(job.next != null && job.enabled && !job.done ? `${nextWords(job, list, now, jobs.zone)}${job.nextLocal ? ` · ${job.nextLocal}` : ''}` : idleWords(job));
  /** what "Run now" does with a term: runs it when it has come, a run on trial when it has not or has fired (the term stays) */
  const runNote = $derived(job.schedule ? '' : job.done ? t('bj.runNote.done') : job.at != null && job.at <= now ? t('bj.runNote.due') : t('bj.runNote.trial'));
  async function run() {
    if (busy) return; busy = 'run'; said = null;
    try { const r = runOf(await jobsApi.run(bot.id, job.id)); said = { text: t(r?.how === 'at' ? 'bj.ran.term' : 'bj.ran.now', { state: r ? stateWords(r.status, r.turn, ends) : '' }), bad: false }; jobs.changed(bot.id); }
    catch (e) { said = { text: t('bj.ran.not', { why: runRefusal(e) }), bad: true }; }
    finally { busy = ''; }
  }
  async function setEnabled() {
    if (busy) return; busy = 'enabled'; said = null;
    try { await jobsApi.update(bot.id, job.id, { enabled: !job.enabled }); jobs.changed(bot.id); }
    catch (e) { said = { text: t('bj.failedAct', { why: msg(e) }), bad: true }; }
    finally { busy = ''; }
  }
  async function remove() {
    if (busy || !window.confirm(t('bj.removeConfirm', { name: job.name }))) return; busy = 'remove'; said = null;
    try { await jobsApi.remove(bot.id, job.id); onremoved(); jobs.changed(bot.id); }
    catch (e) { said = { text: t('bj.failedAct', { why: msg(e) }), bad: true }; }
    finally { busy = ''; }
  }
  /** why a run did not go as planned: skipped, waits, failed, expired */
  const whyOf = (status: string, kind: string | null, reason: string | null) => (['skipped', 'waiting', 'failed', 'expired'].includes(status) ? classWords(status, kind, reason) : '');
</script>

<div class="jcard" data-job-card={job.id}>
  {#if editing}
    <BotJobForm {bot} {list} {job} onclose={oncancel} {saved} bind:dirty />
  {:else}
    <p class="pre jtext" data-job-text>{job.text}</p>
    {#if job.schedule}
      <div class="ikv"><span class="k">{t('bj.f.schedule')}</span><span class="v" data-job-when="schedule">{cronWords(job.form, job.schedule)}{#if job.form}{' · '}<code>{job.schedule}</code>{/if}</span></div>
    {:else}
      <div class="ikv"><span class="k">{t('bj.f.at')}</span><span class="v" data-job-when="at">{job.atLocal ? `${job.atLocal}${list.zone ? ` (${list.zone})` : ''}` : wallAt(job.at)}<span class="muted note" data-job-moment>{t('bj.atMoment')}</span></span></div>
    {/if}
    <div class="ikv"><span class="k">{t('bj.f.next')}</span><span class="v" data-job-next>{nextLine}</span></div>
    <div class="ikv"><span class="k">{t('bj.f.where')}</span><span class="v" data-job-where>{where}{#if job.moved}<span class="muted note" data-job-moved>{t('bj.moved')}</span>{/if}</span></div>
    <!-- (what it says in a room stays in the room) -->
    {#if !job.room || job.resultTo !== 'chat'}<div class="ikv"><span class="k">{t('bj.f.result')}</span><span class="v" data-job-result={job.resultTo}>{t(`bj.result.${job.resultTo}`)}</span></div>{/if}
    <div class="ikv"><span class="k">{t('bj.f.by')}</span><span class="v" data-job-made={job.madeBy}>{t(job.madeBy === 'bot' ? 'bj.by.bot' : 'bj.by.you')}</span></div>
    <div class="ikv sw"><span class="k">{t('bj.f.enabled')}</span><span class="v"><button type="button" class="switch" class:on={job.enabled} aria-pressed={job.enabled} aria-label={t('bj.f.enabled')} data-job-enabled disabled={!!busy} onclick={setEnabled}></button><span class="muted">{t(job.enabled ? 'bj.enabledOn' : 'bj.enabledOff')}</span></span></div>
    <div class="acts">
      <button type="button" class="sm" data-job-run aria-describedby={runNote ? `jrn-${job.id}` : undefined} disabled={!!busy} onclick={run}><Icon name="play" size="s" /> {busy === 'run' ? t('bj.running') : t('bj.run')}</button>
      <button type="button" class="sm" data-job-edit disabled={!!busy} onclick={onedit}><Icon name="edit" size="s" /> {t('bj.edit')}</button>
      <button type="button" class="sm ghost danger" data-job-remove disabled={!!busy} onclick={remove}><Icon name="trash" size="s" /> {t('bj.remove')}</button>
    </div>
    {#if runNote}<p class="muted xs" id="jrn-{job.id}" data-job-run-note>{runNote}</p>{/if}
    <p class="said" class:bad={said?.bad} role="status" data-job-said={said ? (said.bad ? 'bad' : 'ok') : undefined}>{said?.text ?? ''}</p>
    <div class="sec" data-job-runs aria-busy={rs?.loading ?? true}>
      <h4>{t('bj.runs')}</h4>
      {#if rs?.err}<p class="ferr" role="status" data-job-runs-failed>{t('bj.runsFailed', { why: rs.err })}</p>{/if}
      {#if !rs?.value}{#if !rs?.err}<p class="muted xs" role="status">{t('common.loading')}</p>{/if}
      {:else if !rs.value.length}<p class="muted xs" data-job-runs-none>{t('bj.runsNone')}</p>
      {:else}
        <ol class="jruns">
          {#each runs as r (r.id)}
            {@const why = whyOf(r.status, r.kind, r.reason)}
            {@const lw = lineWords(r.line)}
            <li class="jrun" data-run={r.id} data-run-status={r.status} data-run-kind={r.kind ?? ''} data-run-turn={r.turn ?? ''}>
              <span class="rt num">{runAt(r.at)}</span>
              <span class="rw">
                <span class="rs {toneOf(r.status, ends ? r.turn : null)}" data-run-state>{stateWords(r.status, r.turn, ends)}</span>{#if why}{': '}<span data-run-why>{why}</span>{/if}{#if howWords(r.how)}<span class="rh">{' · '}{howWords(r.how)}</span>{/if}
                {#if r.said && ends}<span class="rsaid" title={r.said} data-run-said>{r.said}</span>{/if}
                {#if lw}<span class="rline" data-run-line={r.line}>{lw}</span>{/if}
              </span>
            </li>
          {/each}
        </ol>
        {#if !all && rs.value.length > runs.length}<button type="button" class="xs ghost more" data-job-runs-more onclick={() => (all = true)}>{t('bj.runsMore', { n: rs.value.length - runs.length })}</button>{/if}
      {/if}
    </div>
  {/if}
</div>

<style>
  .jcard { display: flex; flex-direction: column; gap: 7px; min-width: 0; padding: 4px 8px 10px 27px; }
  .pre { margin: 0; white-space: pre-wrap; overflow-wrap: anywhere; font-size: 12.5px; line-height: 1.5; color: var(--fg-1); min-width: 0; }
  .jtext { padding: 6px 9px; border-left: 2px solid var(--line-3); color: var(--fg-2); }
  .ikv { display: flex; align-items: baseline; gap: 10px; min-width: 0; font-size: 12.5px; }
  .ikv .k { flex: none; min-width: 72px; color: var(--fg-3); }
  .ikv .v { flex: 1 1 auto; min-width: 0; overflow-wrap: anywhere; color: var(--fg-2); }
  .ikv.sw { align-items: center; }
  .ikv.sw .v { display: flex; align-items: center; gap: 8px; }
  code { font-family: var(--mono); font-size: 12px; color: var(--fg-2); overflow-wrap: anywhere; }
  .note { display: block; margin-top: 2px; font-size: 12px; }
  .muted { color: var(--fg-3); }
  .xs { font-size: 12px; }
  p.muted { margin: 0; overflow-wrap: anywhere; }
  .acts { display: flex; gap: 8px; flex-wrap: wrap; }
  .said { margin: 0; font-size: 12px; line-height: 1.45; color: var(--fg-2); overflow-wrap: anywhere; }
  .said:empty { display: none; }
  .said.bad { color: var(--bad); }
  .ferr { margin: 0; font-size: 12px; color: var(--bad); overflow-wrap: anywhere; }
  .sec { display: flex; flex-direction: column; gap: 5px; min-width: 0; padding-top: 4px; border-top: 1px solid var(--line-1); }
  .sec h4 { margin: 0; font-size: 12px; font-weight: 600; letter-spacing: .05em; text-transform: uppercase; color: var(--fg-3); }
  .jruns { list-style: none; margin: 0; padding: 0; display: flex; flex-direction: column; gap: 5px; min-width: 0; }
  .jrun { display: flex; align-items: baseline; gap: 7px; min-width: 0; font-size: 12px; line-height: 1.45; color: var(--fg-2); }
  .rt { flex: none; min-width: 36px; max-width: 45%; white-space: nowrap; overflow: hidden; text-overflow: ellipsis; color: var(--fg-3); font-size: 12px; }
  .rw { flex: 1 1 auto; min-width: 0; overflow-wrap: anywhere; }
  .rs.ok { color: var(--ok); } .rs.warn { color: var(--warn-text, var(--warn)); } .rs.bad { color: var(--bad); }
  .rh { color: var(--fg-3); }
  /* the start of the answer: one line of plain text, cut — a long word or markup does not widen the panel */
  .rsaid { display: block; margin-top: 1px; padding-left: 8px; border-left: 2px solid var(--line-2); overflow: hidden; text-overflow: ellipsis; white-space: nowrap; color: var(--fg-2); }
  .rline { display: block; font-size: 12px; color: var(--fg-3); }
  .more { align-self: flex-start; color: var(--fg-2); }
  @media (any-pointer: coarse), (max-width: 599px) { .acts button, .more { min-height: 44px; } .switch { min-width: 44px; } }
</style>
