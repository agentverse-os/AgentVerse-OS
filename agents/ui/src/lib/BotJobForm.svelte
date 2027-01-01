<!-- The form of a bot's job: the owner's own job for the bot (`POST …/jobs` — exactly the fields of the form), or an edit of any job (`PUT
     …/jobs/{job}` — what changed alone: a schedule or a term sent again would start the job anew, and the term of one that fired would be refused as
     past). The name, the text, when — a schedule (cron of the owner's clock, its preview by the same code as the routines', logic.svelte.ts in
     WebAssembly, on the clock of the service's table of the owner's zone) or once (a date and a time of the owner's clock: kept as a moment) —,
     where the result goes (with what each choice means), the switch. A job the bot set stays the bot's after the owner's edit: it comes to the bot
     as an event of the system — said here. A refusal of the service stands at its field, in words. -->
<script lang="ts">
  import { onMount } from 'svelte';
  import { msg } from './state.svelte';
  import type { Bot } from './api';
  import { logic } from './logic.svelte';
  import { jobs } from './jobsState.svelte';
  import { jobsApi, jobOf, cronWords, wallIn, wallWords, offsetWall, refusalOf, refusalWords, RESULT_TO, type Job, type JobsList, type JobBody, type JobField, type ResultTo } from './botJobs';
  import { t } from './i18n';
  let { bot, list, job, onclose, saved, dirty = $bindable(false) }: { bot: Bot; list: JobsList; job: Job | null; onclose: () => void; saved: (id: number) => void; dirty?: boolean } = $props();
  const uid = `jf${Math.random().toString(36).slice(2, 8)}`;
  // (the form starts from the job as it was when it opened, and an edit is told against it — not against the job read again meanwhile: the
  // bot or another device may have changed it, and what they changed is not sent back; a new one — every day at 9:00, or tomorrow at 9:00
  // of the owner's clock)
  const init = (() => job)();
  // ("tomorrow" on the clock of the list: the owner's zone, or the service's own clock when none is set — botJobs.ts `wallIn`)
  const tomorrow = (() => (wallIn(list, Date.now() + list.skew + 86_400_000, jobs.zone) ?? '').slice(0, 10))();
  let name = $state(init?.name ?? '');
  let text = $state(init?.text ?? '');
  let kind = $state<'schedule' | 'at'>(init && !init.schedule ? 'at' : 'schedule');
  let cron = $state(init?.schedule ?? '0 9 * * *');
  let date = $state(init?.atLocal?.slice(0, 10) ?? tomorrow);
  let time = $state(init?.atLocal?.slice(11, 16) ?? '09:00');
  let resultTo = $state<ResultTo>(init?.resultTo ?? 'chat');
  let enabled = $state(init?.enabled ?? true);
  // (the fields as the form started: the owner changed something in it — `dirty` —, and a press that would drop it otherwise than "Cancel" or
  // saving asks first: BotJobs.svelte)
  const fields = () => JSON.stringify([name, text, kind, cron, date, time, resultTo, enabled]);
  const start = fields();
  const changed = $derived(fields() !== start);
  $effect(() => { dirty = changed; return () => { dirty = false; }; });
  let errs = $state<Partial<Record<JobField, string>>>({});
  let busy = $state(false);
  let nameEl = $state<HTMLInputElement | null>(null);
  // (the press that opened the form — "Edit", "＋ Job" — is gone with it: the keyboard's focus goes to its first field, not to nowhere)
  onMount(() => { void logic.load(); void jobs.loadZone(); if (!document.activeElement || document.activeElement === document.body) nameEl?.focus(); });
  const PRESETS = $derived<[string, string][]>([['0 3 * * *', t('rt.preDaily')], ['0 9 * * 1-5', t('rt.preWeekdays')], ['0 * * * *', t('rt.preHourly')], ['*/30 * * * *', t('rt.preHalfHour')], ['0 8 * * 1', t('rt.preMonday')]]);
  /** what the schedule typed will do: not a schedule; no minute within 60 days; its words and the next three minutes on the owner's clock (none
   *  until the zone is read). null — the module is not up: the service checks it on saving */
  const preview = $derived.by(() => {
    if (kind !== 'schedule') return null;
    const z = jobs.zone; const now = Date.now() + list.skew;
    const a = logic.cron(cron, now / 1000, 3, z?.offsets ?? [[0, 0]]);
    if (!a) return null;
    if (!a.valid) return { state: 'bad' as const, label: '', next: [] as string[] };
    const today = z ? offsetWall(now, z.offsets) : null;
    return { state: a.next.length ? 'ok' as const : 'never' as const, label: cronWords(a.form, cron.trim()), next: z ? a.next.map(s => wallWords(offsetWall(s * 1000, z.offsets), today)) : [] };
  });
  const termWords = $derived(kind === 'at' && /^\d{4}-\d{2}-\d{2}$/.test(date) && /^\d{2}:\d{2}$/.test(time) ? wallWords(`${date} ${time}`, wallIn(list, Date.now() + list.skew, jobs.zone)) : '');
  const clock = $derived(list.zone ? t('bj.onClock', { zone: list.zone }) : t('bj.onServerClock'));
  /** what of the job changed since the form opened (the bot, another device: the hub's `bot_jobs` read the list again) — said over the form;
   *  the fields stay as the owner has them, and saving sends what he changed alone */
  const meanwhile = $derived.by(() => {
    const j = job, o = init; if (!j || !o) return '';
    const f = [j.name !== o.name && 'name', j.text !== o.text && 'text', j.schedule !== o.schedule && 'schedule', j.at !== o.at && 'at', j.resultTo !== o.resultTo && 'result', j.enabled !== o.enabled && 'enabled'].filter((x): x is string => !!x);
    return f.length ? t('bj.meanwhile', { what: f.map(x => t(`bj.mw.${x}`)).join(', ') }) : '';
  });
  async function save() {
    if (busy) return; errs = {};
    const nm = name.trim(), tx = text.trim(), cr = cron.trim().replace(/\s+/g, ' '), at = `${date} ${time}`;
    // (an edit keeps a name: the service takes an empty one for "not said" and keeps the one before — said at the field, the form stays, nothing
    // goes; a new job's empty name is the first line of its text)
    if (job && !nm && (init ?? job).name) { errs = { name: t('bj.err.name') }; return; }
    if (!tx) { errs = { text: t('bj.err.text') }; return; }
    if (kind === 'schedule' && !cr) { errs = { schedule: t('bj.err.bad_schedule') }; return; }
    if (kind === 'at' && (!date || !time)) { errs = { at: t('bj.err.bad_time') }; return; }
    let body: JobBody;
    if (!job) body = { name: nm, text: tx, ...(kind === 'schedule' ? { schedule: cr } : { at }), result_to: resultTo, enabled };
    else {
      const was = init ?? job;
      body = {};
      if (nm && nm !== was.name) body.name = nm;
      if (tx !== was.text.trim()) body.text = tx;
      if (kind === 'schedule' && cr !== (was.schedule ?? '')) body.schedule = cr;
      if (kind === 'at' && at !== (was.atLocal ?? '')) body.at = at;
      if (resultTo !== was.resultTo) body.result_to = resultTo;
      if (enabled !== was.enabled) body.enabled = enabled;
      if (!Object.keys(body).length) { onclose(); return; }
    }
    busy = true;
    try {
      const r = jobOf(job ? await jobsApi.update(bot.id, job.id, body) : await jobsApi.create(bot.id, body));
      jobs.changed(bot.id);
      if (r) saved(r.id); else onclose();
    } catch (e) {
      // (a refusal of the service's own routes carries its status: api.ts `own`)
      const words = msg(e); const status = (e as { status?: unknown } | null)?.status;
      if (status === 400 || status === 404) {
        const { kind: k, field } = refusalOf(words, (e as { body?: { kind?: unknown } } | null)?.body?.kind);
        // (`too_long` names the name and the text both: the one that is too long)
        const f: JobField = k === 'too_long' ? ([...nm].length > list.limits.name ? 'name' : 'text') : field;
        errs = { [f]: refusalWords(k, words, list.limits) };
      } else errs = { form: t('bj.failedAct', { why: words }) };
    } finally { busy = false; }
  }
  const ids = (f: JobField) => (errs[f] ? `${uid}-e-${f}` : undefined);
</script>

{#snippet err(f: JobField)}{#if errs[f]}<p class="ferr" id="{uid}-e-{f}" role="alert" data-job-err={f}>{errs[f]}</p>{/if}{/snippet}

<form class="jform" data-job-form={job?.id ?? 'new'} onsubmit={(e) => { e.preventDefault(); void save(); }}>
  <b class="jft">{job ? t('bj.editTitle') : t('bj.newTitle')}</b>
  {#if meanwhile}<p class="wline" role="status" data-job-changed>{meanwhile}</p>{/if}
  {#if job?.madeBy === 'bot'}<p class="muted xs" data-job-bots>{t('bj.botsJob')}</p>{/if}
  <fieldset class="jfs" disabled={busy}>
    <label class="fl" for="{uid}-name">{t('bj.f.name')}</label>
    <input id="{uid}-name" class="sm" bind:this={nameEl} maxlength={list.limits.name} placeholder={t('bj.f.namePh')} aria-invalid={errs.name ? 'true' : undefined} aria-describedby={ids('name')} data-job-f="name" bind:value={name} />
    {@render err('name')}
    <label class="fl" for="{uid}-text">{t('bj.f.text')}</label>
    <textarea id="{uid}-text" rows="3" maxlength={list.limits.text} placeholder={t('bj.f.textPh')} aria-invalid={errs.text ? 'true' : undefined} aria-describedby={ids('text')} data-job-f="text" bind:value={text}></textarea>
    {@render err('text')}
    <div class="fl" id="{uid}-when">{t('bj.f.when')}</div>
    <div class="seg kind" role="group" aria-labelledby="{uid}-when">
      <button type="button" class:active={kind === 'schedule'} aria-pressed={kind === 'schedule'} data-job-kind="schedule" onclick={() => (kind = 'schedule')}>{t('bj.kind.schedule')}</button>
      <button type="button" class:active={kind === 'at'} aria-pressed={kind === 'at'} data-job-kind="at" onclick={() => (kind = 'at')}>{t('bj.kind.at')}</button>
    </div>
    {#if kind === 'schedule'}
      <div class="inl">
        <input class="sm mono cron" aria-label={t('bj.f.schedule')} aria-invalid={errs.schedule || preview?.state === 'bad' ? 'true' : undefined} aria-describedby={ids('schedule')} placeholder="0 9 * * *" data-job-f="schedule" bind:value={cron} />
        <select class="sm" aria-label={t('rt.presets')} value="" onchange={(e) => { const v = e.currentTarget.value; if (v) cron = v; e.currentTarget.value = ''; }}><option value="">{t('rt.presets')}</option>{#each PRESETS as [c, l] (c)}<option value={c}>{l}</option>{/each}</select>
      </div>
      {#if preview}<p class="muted xs pv" class:bad={preview.state === 'bad'} class:warn={preview.state === 'never'} role="status" data-job-preview={preview.state}>{#if preview.state === 'bad'}{t('rt.cronBad')}{:else}{preview.label}{#if preview.state === 'never'}{' · '}{t('rt.cronNever')}{:else if preview.next.length}{' · '}{t('rt.next')} {preview.next[0]}{#if preview.next.length > 1}{' · '}{t('rt.nextThen', { list: preview.next.slice(1).join(', ') })}{/if}{/if}{/if}</p>{/if}
      <p class="muted xs">{t('rt.cronHint')} · {t('bj.gap', { gap: list.limits.gap })} · {clock}</p>
      {@render err('schedule')}
    {:else}
      <div class="inl"><input type="date" class="sm" aria-label={t('bj.f.date')} aria-invalid={errs.at ? 'true' : undefined} aria-describedby={ids('at')} data-job-f="date" bind:value={date} /><input type="time" class="sm" aria-label={t('bj.f.time')} aria-invalid={errs.at ? 'true' : undefined} data-job-f="time" bind:value={time} /></div>
      {#if termWords}<p class="muted xs" data-job-term>{termWords}</p>{/if}
      <p class="muted xs" data-job-moment>{clock} · {t('bj.far', { far: list.limits.far })} · {t('bj.atMoment')}</p>
      {@render err('at')}
    {/if}
    <div class="fl" id="{uid}-rto">{t('bj.f.result')}</div>
    <div class="rto" role="radiogroup" aria-labelledby="{uid}-rto" aria-describedby={ids('result_to')}>
      {#each RESULT_TO as r (r)}
        <label class="ro"><input type="radio" name="{uid}-rto" value={r} data-job-rto={r} bind:group={resultTo} /> {t(`bj.result.${r}`)}</label>
        {#if r !== 'chat'}<p class="muted xs rh" data-job-rto-hint={r}>{t(`bj.result.${r}Hint`)}</p>{/if}
      {/each}
    </div>
    {@render err('result_to')}
    <label class="ro on"><input type="checkbox" data-job-f="enabled" bind:checked={enabled} /> {t('bj.f.enabledBox')}</label>
  </fieldset>
  {@render err('form')}
  <div class="acts"><button type="submit" class="sm primary" data-job-save disabled={busy}>{busy ? t('bj.saving') : job ? t('common.save') : t('bj.create')}</button><button type="button" class="sm ghost" data-job-cancel disabled={busy} onclick={onclose}>{t('rt.cancel')}</button></div>
</form>

<style>
  .jform { display: flex; flex-direction: column; gap: 6px; min-width: 0; padding: 8px 10px; border: 1px solid var(--line-2); border-radius: var(--r-2); background: var(--bg-1); }
  .jft { font-size: 12.5px; color: var(--fg-1); }
  fieldset.jfs { display: flex; flex-direction: column; align-items: stretch; gap: 6px; border: 0; margin: 0; padding: 0; min-width: 0; }
  .fl { font-size: 12px; color: var(--fg-2); margin-top: 2px; }
  input.sm, textarea, select { width: 100%; min-width: 0; }
  textarea { font-size: 12.5px; line-height: 1.5; resize: vertical; }
  .inl { display: flex; gap: 6px; flex-wrap: wrap; min-width: 0; }
  .inl > * { flex: 1 1 120px; }
  .inl > .cron { flex: 2 1 150px; }
  .kind { align-self: flex-start; max-width: 100%; }
  .kind button { min-width: 0; height: auto; min-height: 26px; padding: 3px 10px; white-space: normal; }
  .muted { color: var(--fg-3); }
  .xs { font-size: 12px; line-height: 1.45; }
  p.muted { margin: 0; overflow-wrap: anywhere; min-width: 0; }
  .pv.bad { color: var(--bad); } .pv.warn { color: var(--warn-text, var(--warn)); }
  .rto { display: flex; flex-direction: column; gap: 3px; min-width: 0; }
  .ro { display: inline-flex; align-items: center; gap: 6px; font-size: 12.5px; color: var(--fg-1); cursor: pointer; }
  .rh { padding-left: 22px; }
  .ferr { margin: 0; font-size: 12px; color: var(--bad); overflow-wrap: anywhere; }
  /* the job changed while the owner edited it: in the tone of the block's other warnings */
  .wline { margin: 0; padding: 6px 9px; border-radius: var(--r-1); background: var(--warn-soft); color: var(--fg-1); font-size: 12px; line-height: 1.45; overflow-wrap: anywhere; }
  .acts { display: flex; gap: 8px; flex-wrap: wrap; justify-content: flex-end; margin-top: 2px; }
  @media (any-pointer: coarse), (max-width: 599px) { .acts button, .kind button, input.sm, select { min-height: 44px; } .ro { min-height: 36px; } }
</style>
