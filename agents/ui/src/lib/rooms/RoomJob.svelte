<!-- One schedule of the room: what it asks, whom, when, what a day of it costs, its past runs; `new` — the form of one that is not there yet. A name the text
     begins with moves "Who answers", as it says in a message who answers. One a bot has set is his: nobody is chosen there, and it wakes no stopped workspace
     until the owner makes its text his own word — under the whole of the text, and not while something here is typed and not saved. What was typed stays when the
     page is left, and it is said that it is not saved; "Cancel" forgets it. -->
<script lang="ts" module>
  /** His press has led to line `n` of the feed, and the workspace may take that run back a moment later — it alone knows what a bot may spend in a day —: the line goes, and he is told why (one that ended quietly may go too, into the grey line before it: its last run was not skipped) */
  function follow(s: Schedule, job: number, n: number, r: OpenRoom) {
    if (!n) return; let over = false; const end = () => { if (over) return; over = true; clearTimeout(c); setTimeout(off); }, c = setTimeout(() => end(), 120_000);
    const off = $effect.root(() => { $effect(() => { if (over || !r.live?.hid.includes(n)) return; untrack(() => { end(); void s.read().then(() => { const j = s.one(job); if (j?.last?.status === 'skipped') toast(notRun(j), 'bad'); }); }); }); });
  }
</script>
<script lang="ts">
  import { onDestroy, onMount, tick, untrack } from 'svelte';
  import Icon from '../Icon.svelte';
  import WakeSwitch from '../WakeSwitch.svelte';
  import WhenPick from '../ui/WhenPick.svelte';
  import { locale, t } from '../i18n';
  import { data, ui } from '../state.svelte';
  import { toast } from '../toast.svelte';
  import type { Asks, JobChange, RoomJob } from '../roomsLite';
  import { askRoom } from './ask';
  import { changeOf, NEW, type Id, type Schedule, type Time, type Typed } from './jobs.svelte';
  import { amiss, clockOf, costOf, daySays, endSays, lastCost, limitSays, notRun, nowSays, ranAt, rateOf, savedSays, stuckSays, waitsSay, whomOf } from './jobsSay';
  import type { OpenRoom } from './open.svelte';
  import { costSays, whoSays } from './say';
  import type { Clock } from '../when';
  import { namesAt, strange } from './who';
  let { r, s, id, clock, first = false, onclose, onroom, onfeed }: { r: OpenRoom; s: Schedule; id: Id; clock: Clock; /** there is nothing in the schedule yet: this form stands in the place of the list */ first?: boolean; /** one step back, if this job is what he still looks at */ onclose: (id: Id) => void; /** the room itself */ onroom: () => void; /** … a line of its feed: this page stays under it, and Back leads here again */ onfeed: () => void } = $props();
  // svelte-ignore state_referenced_locally (another job is another form: RoomJobs.svelte keys it; and when it is taken down `id` is that of the next one already)
  const own: Id = id;
  const uid = $props.id(), PAST = 5, name = (bot: string) => r.bot(bot).name;
  const job = $derived(s.one(id)), his = $derived(job?.made_by === 'bot'), d = $derived<Typed>(s.typed[id] ?? {}), room = $derived(r.shown), ws = $derived(room?.workspace ?? '');

  // ---------- what stands in the fields, and what of it is new
  const text = $derived(d.text ?? job?.text ?? ''), asks = $derived<Asks>(d.asks ?? job?.asks ?? 'lead'), time = $derived<Time>(d.time ?? (job ? (job.schedule ? { cron: job.schedule } : { at: job.at_local }) : { cron: NEW }));
  const cron = $derived('cron' in time ? time.cron : ''), at = $derived('at' in time ? time.at : ''), same = (a: Asks, b: Asks) => JSON.stringify(a) === JSON.stringify(b);
  const change = $derived<JobChange>(job ? changeOf(job, d) : {});
  const dirty = $derived(Object.keys(change).length > 0), over = $derived([...text.trim()].length - s.most), rate = $derived(cron ? rateOf(cron, clock) : null), often = $derived(!!rate && rate.gap < (s.list?.limits.gap_min ?? 0) * 60);
  /** What stands in the picker: it says itself what is wrong there. A time that is kept and has passed — it went once already — holds nothing back: the text can be run again */
  let pick = $state.raw<{ kind: string; fresh: boolean }>({ kind: '', fresh: false }), ta = $state<HTMLTextAreaElement | null>(null);
  const wrong = $derived(often || (pick.kind === 'bad' && (pick.fresh || !!d.time || !job)));
  const many = (n: number) => n.toLocaleString(locale());
  const missing = $derived(id === 'new' && s.full ? t('rm.r.jobs', { max: s.list!.limits.jobs }) : !text.trim() ? t('rm.r.job_empty') : over > 0 ? t('rm.m.over', { n: many(over) }) : '');
  /** what he typed back to what the job has is no change: the next text of the bot is to stand here, not that one */
  function put(v: Typed) {
    no = ''; const j = job, n: Typed = { ...d, ...v }; if (j && n.text === j.text) delete n.text; if (j && n.asks && same(n.asks, j.asks)) delete n.asks;
    if (j && n.time && ('cron' in n.time ? n.time.cron === j.schedule : !j.schedule && n.time.at === j.at_local)) delete n.time; s.type(id, n);
  }
  /** a name the text begins with chooses who answers, one that is taken away gives him back who was chosen before; what he chooses by hand holds until the names change */
  function typed(v: string) {
    if (his) return put({ text: v }); const n = namesAt(v, r.bots), key = n.all ? 'all' : n.to.join(' '), was = d.named ?? (() => { const o = namesAt(job?.text ?? '', r.bots); return o.all ? 'all' : o.to.join(' '); })();
    if (key === was) return put({ text: v }); put({ text: v, named: key, ...(key ? { asks: n.all ? 'all' : n.to, before: was ? d.before ?? 'lead' : asks } : { asks: d.before ?? 'lead' }) });
  }
  const choose = (v: string) => { if (v !== 'some') put({ asks: v === 'lead' || v === 'all' ? v : [v], before: v === 'lead' || v === 'all' ? v : [v] }); };
  const chosen = $derived(!Array.isArray(asks) ? asks : asks.length === 1 && room?.bots.includes(asks[0]) ? asks[0] : 'some'), who = $derived(his ? [] : whomOf(asks, room));
  /** somebody it names is not here any more: who answers in his place */
  const away = $derived(!his && Array.isArray(asks) ? asks.filter((b) => !room?.bots.includes(b)) : []);

  // ---------- what comes of it
  const runs = $derived(typeof id === 'number' ? s.runs[id] : undefined), perDay = $derived(rate && !often ? daySays(rate.times, lastCost(job, runs)) : '');
  const limited = $derived((his ? [] : who).some((b) => (data.bot(b)?.budget_day_usd ?? 0) > 0));
  /** "Wake on a message" is off here: nothing wakes the workspace, whoever has set it (not known yet is not "no") */
  const still = $derived(!data.wakes() || data.wakeOf(ws)?.on === false);
  let all = $state(false); const past = $derived(all ? runs ?? [] : (runs ?? []).slice(0, PAST));

  // ---------- the presses
  let busy = $state<'' | 'save' | 'run' | 'wake'>(''), no = $state(''), alive = true;
  /** it was opened with something in it that he had typed before and not saved */
  const begun = untrack(() => s.unsaved(own)), draft = $derived(!begun ? '' : id === 'new' ? (text.trim() ? t('rm.j.draftNew') : '') : job && dirty ? t('rm.j.draft', { now: nowSays(job, change, clock, room, name) }) : '');
  const waits = $derived(waitsSay(job, clock)), stuck = $derived(typeof id === 'number' ? stuckSays(s.stuck[id]) : '');
  /** Left with something in it: he is told, wherever he looks now, and can save it there — unless it could not be saved as it is */
  onDestroy(() => {
    // (closed while it is being saved: the first message of a room makes the list, and the list is there before the answer is. What came of it the end of the saving says)
    alive = false; if (busy) return; const half = pick.kind === 'bad' && pick.fresh, words = s.typed[own]?.text; if (!half && !s.unsaved(own)) return; const can = !half && (words === undefined || (!!words.trim() && [...words.trim()].length <= s.most));
    const save = () => void s.keep(own).then((no) => toast(no || savedSays(s.one(own === 'new' ? s.added : own), clockOf(s.list, r.now)), no ? 'bad' : 'ok'));
    s.left(own, toast(t(own === 'new' ? 'rm.j.unsavedNew' : 'rm.j.unsaved'), 'info', can ? { label: t('common.save'), run: save } : undefined));
  });
  let pressed: HTMLElement | null = null;
  /** refused: said here, or — the page was left meanwhile — over whatever he looks at now */
  const refused = (why: string) => { if (!alive) return toast(why, 'bad'); no = why; const el = pressed; void tick().then(() => { if (el?.isConnected && document.activeElement === document.body) el.focus({ preventScroll: true }); }); };
  /** the whole of the text is seen, however long: the browser sizes the field by it (jobs.css), one that cannot is helped */
  const sizes = typeof CSS !== 'undefined' && !!CSS.supports?.('field-sizing', 'content');
  function grow() { const e = ta; if (!e || sizes) return; e.style.height = '0'; e.style.height = `${e.scrollHeight + e.offsetHeight - e.clientHeight}px`; }
  $effect(() => { void text; void ta; grow(); });
  onMount(() => { s.back(own); if (own === 'new') s.added = 0; const ro = new ResizeObserver(grow); if (ta?.parentElement) ro.observe(ta.parentElement); if (id === 'new' && !ui.coarse) ta?.focus({ preventScroll: true }); void zone(); return () => ro.disconnect(); });
  /** Nobody has set whose clock it is: this device's, by the rule the app has for that (state.svelte.ts `loadRoutines`: the first of his browsers to ask, while nothing goes by the server's clock yet) */
  async function zone() { if (s.list?.zone_set !== false || data.zoneAsked || s.list.jobs.some((j) => j.enabled && !j.done)) return; await data.loadRoutines(); }
  // (it is set now, here or meanwhile on another device: the list says by whose clock it goes)
  let known = ''; $effect(() => { const z = data.routinesZone.name ?? ''; if (s.list?.zone_set === false && z && z !== known) { known = z; void s.read(); } });

  function stop(): boolean { if (busy) return true; no = ''; pressed = document.activeElement as HTMLElement | null; if (missing || wrong) { if (missing) ta?.focus(); return true; } return false; }
  // (the first one saved, the list takes the place of this form by itself)
  async function save() { if (stop()) return; const whole = first, sends = id === 'new' || dirty; busy = 'save'; const why = await s.keep(id); busy = ''; if (why) return refused(why); if (sends) toast(savedSays(s.one(id === 'new' ? s.added : id), clock)); if (!whole) onclose(id); }
  async function run() {
    if (typeof id !== 'number' || stop()) return; const sends = dirty; busy = 'run'; const why = await s.keep(id), a = why ? { no: why, line: 0 } : await s.run(id); busy = ''; if (sends && !why) read = seen(); if (a.no) return refused(sends && !why ? t('rm.j.savedNot', { why: a.no }) : a.no); follow(s, id, a.line, r);
    // (its line comes with the next reading; one that does not come leads to the end of the feed)
    void (a.line ? r.openAt(a.line) : r.read()); if (alive) onfeed();
  }
  /** What stood here when he began to read it. The bot may change his text under the owner's eyes: the press is for what he has read, the service says that it is another by now — and only then is the next press for that one */
  const seen = () => (job ? { text: job.text, schedule: job.schedule, at: job.at_local } : null); let read: ReturnType<typeof seen> = null; $effect(() => { if (job && !read) read = seen(); });
  async function wake() {
    if (typeof id !== 'number' || !job || dirty || pick.fresh || busy) return; busy = 'wake'; no = ''; pressed = document.activeElement as HTMLElement | null; const w = read ?? seen()!, why = await s.change(id, { mine: true, text: w.text, ...(w.schedule ? { schedule: w.schedule } : { at: w.at }) }); busy = '';
    if (!why) return void toast(t('rm.j.woken')); if (why === t('rm.r.job')) read = seen(); refused(why);
  }
  async function drop() { if (typeof id !== 'number' || !job || busy) return; if (await askRoom({ title: t('rm.j.del', { name: job.name }), lines: [t('rm.j.delLose')], yes: t('rm.q.delYes'), bad: true, go: () => s.remove(id) })) onclose(id); }
  function cancel() { s.type(id, null); if (first) onroom(); else onclose(id); }
  /** where a past run stands in the feed: its own line, or the grey one it was folded into */
  function lead(line: number) { void r.openAt(line); onfeed(); }
</script>

<form class="content room-form" aria-busy={busy ? 'true' : undefined} data-job-form={id} onsubmit={(e) => { e.preventDefault(); void save(); }}>
  <div class="rf-in" inert={!!busy}>
    {#if first}<p class="rj-first">{t('rm.j.first')}</p>{/if}
    {#if draft}<p class="rj-held" data-job-draft>{draft}</p>{/if}
    {#if job?.held}<p class="rj-held" data-job-held>{t('rm.j.held', { bot: name(job.bot) })}</p>{:else if waits}<p class="rj-held" data-job-waits>{waits}</p>{/if}
    {#if stuck}<p class="rj-held" role="alert" data-job-stuck>{stuck}</p>{/if}
    <div class="rf-f"><label for="{uid}-t">{t(his ? 'rm.j.whatBot' : 'rm.j.what')}</label><textarea id="{uid}-t" bind:this={ta} rows="2" data-job-text aria-invalid={over > 0 ? 'true' : undefined} value={text} oninput={(e) => typed(e.currentTarget.value)}></textarea></div>
    {#if his}
      <div class="rj-wake" data-job-asleep>{#if still}<p>{t('rm.j.wakeOff')}</p><WakeSwitch {ws} compact />{:else}<p><b>{t('rm.j.asleep')}</b> {t('rm.j.wakeHow')}</p><button class="sm" type="button" data-job-wake disabled={dirty || pick.fresh || !!busy} aria-busy={busy === 'wake' ? 'true' : undefined} onclick={() => void wake()}>{busy === 'wake' ? t('rm.j.saving') : t('rm.j.wake')}</button>{#if dirty || pick.fresh}<p class="rs-hint">{t('rm.j.saveFirst')}</p>{/if}{/if}</div>
    {:else}
      <div class="rf-f"><label for="{uid}-w">{t('rm.j.who')}</label>
        <select id="{uid}-w" data-job-who value={chosen} onchange={(e) => choose(e.currentTarget.value)}>
          <option value="lead">{t('rm.j.lead', { bot: name(room?.lead ?? '') })}</option>{#if (room?.bots.length ?? 0) > 1 || chosen === 'all'}<option value="all">{t('rm.j.all')}</option>{/if}{#each r.bots as b (b.id)}<option value={b.id}>{b.name}</option>{/each}
          {#if chosen === 'some'}<option value="some">{(asks as string[]).map(name).join(', ')}</option>{/if}
        </select>
        {#if asks === 'all' && costSays(who.length)}<p class="rs-hint" data-job-cost>{costSays(who.length)}</p>{/if}
        {#if asks === 'lead' && strange(text, r.bots)}<p class="rs-hint warn" data-job-strange>{t('rm.a.nobody', { who: whoSays(who, false, name) })}</p>{/if}
        {#if away.length}<p class="rs-hint" data-job-away>{away.map((b) => t('rm.r.not_out', { bot: name(b) })).join(', ')}{who.length ? ` · ${whoSays(who, false, name)}` : ''}</p>{/if}</div>
    {/if}
    <WhenPick {cron} {at} {clock} once brief row="rf-f" cls="rf-when" label={t('rm.j.when')} first={t('rm.j.when')} far={s.list?.limits.far_days ?? 366} past={waits ? '' : undefined} off={!!job && !job.enabled} onpick={(v) => put({ time: v })} onsays={(kind, fresh) => { pick = { kind, fresh }; }} />
    {#if often}<p class="rf-next no" role="alert" data-job-often>{t('rm.r.job_too_often', { max: s.list!.limits.gap_min })}</p>{:else if perDay && pick.kind !== 'bad'}<p class="rf-next" data-job-day>{perDay}</p>{/if}
    <div class="rj-says">
      <p class="rs-hint" data-job-limit>{t('rm.j.limit', { sum: limitSays(r.live?.today) })}</p>
      {#if limited}<p class="rs-hint" data-job-budget>{t('rm.j.budget')}</p>{/if}
      {#if !his}<p class="rs-hint">{t('rm.j.hush')}</p>{#if still}<p class="rs-hint" data-job-still>{t('rm.j.wakeOff')}</p><WakeSwitch {ws} compact />{/if}{/if}
    </div>
    {#if job}
      <div class="rs-acts"><button class="sm" type="button" data-job-run disabled={!!busy || !!missing || wrong} aria-busy={busy === 'run' ? 'true' : undefined} onclick={() => void run()}><Icon name="play" size="s" />{t(busy === 'run' ? 'rm.j.running' : dirty ? 'rm.j.saveRun' : 'rm.j.run')}</button></div>
      <div class="rf-f" data-job-runs><span class="rf-h" id="{uid}-r">{t('rm.j.runs')}</span>
        {#if !runs}<p class="rs-hint" role="status">{s.error ? t('rm.j.unread', { why: s.error }) : t('common.loading')}</p>
        {:else if !runs.length}<p class="rs-hint">{t('rm.j.noRuns')}</p>
        {:else}<ol class="rj-runs" aria-labelledby="{uid}-r">{#each past as x, i (`${x.due}:${x.how}:${runs.length - i}`)}
            {@const says = [endSays(x), costOf(x)].filter(Boolean).join(' · ')}
            <li>{#if x.line}<button class="ghost rj-run" type="button" data-leads={x.line} onclick={() => lead(x.line)}><time>{ranAt(x.due, clock)}</time><span class:warn={amiss(x)}>{says}</span><Icon name="chevronRight" size="s" /></button>{:else}<span class="rj-run"><time>{ranAt(x.due, clock)}</time><span class:warn={amiss(x)}>{says}</span></span>{/if}</li>{/each}</ol>
          {#if runs.length > past.length}<span><button class="link rj-more" type="button" onclick={() => { all = true; }}>{t('rm.more', { n: runs.length - past.length })}</button></span>{/if}{/if}</div>
      <div class="rj-drop"><button class="sm danger" type="button" data-job-delete onclick={() => void drop()}><Icon name="trash" size="s" />{t('rm.q.delYes')}</button></div>
    {/if}
  </div>
  <div class="rf-foot"><div class="rf-in">
    {#if no}<p class="rf-no" role="alert">{no}</p>{/if}
    <div class="rf-acts"><button type="button" data-cancel disabled={!!busy} onclick={cancel}>{t('rt.cancel')}</button><span class="rf-why" role="status">{missing}</span><button class="primary" data-save disabled={!!busy || !!missing || wrong} aria-busy={busy === 'save' ? 'true' : undefined}>{busy === 'save' ? t('rm.j.saving') : t('common.save')}</button></div>
  </div></div>
</form>
