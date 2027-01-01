<!-- When something goes by itself: how often, at what time, and what comes of it — not a schedule, never within 60 days, or the next three starts. Taken out of the
     workflows' "Start" (flow/WhenField.svelte has it for them), and used by the schedule of a room, which has "once" too (`once`): a date and a time of the owner's
     clock. A choice of the list is handed over at once (`onpick`); a field when it is left, at Enter, or when the wheel of a phone's clock is closed: a schedule
     half typed would start a run. What does not read is not handed over, and says so — in a room it stays in its field until it is put right: a number put back in
     silence would be saved as if it were his. Whose the clock is, what the service has said of what is kept (`fault`) and how a field looks (`row`: the class of its
     box) is told by whoever shows it. In a box on a card (`onclose`: Escape closes it; the box is the card's, the room round the fields is here) the fields are as
     low as its rows. -->
<script lang="ts">
  import { onDestroy, onMount, untrack } from 'svelte';
  import { t, lang } from '../i18n';
  import { logic } from '../logic.svelte';
  import { SIZE } from '../flowsLite';
  import { atFault, atWords, foreignZone, looksLikeCron, nextStarts, readAt, readCron, startsWords, writeAt, writeCron, type Clock, type When } from '../when';
  let { cron, at = '', clock, once = false, off = false, fault = null, past, label = t('fl.f.how'), first = t('fl.f.often'), row = 'fl-f', cls = '', far = 366, brief = false, onpick, onsays, onclose }: {
    /** the schedule that is kept; '' beside `once` — it goes once, at `at` */ cron: string; /** "2026-12-31 18:00" */ at?: string; clock: Clock; once?: boolean;
    /** it is switched off: its starts are said as what will be */ off?: boolean; fault?: { kind: 'bad' | 'never'; text: string } | null; /** once: what is said of the kept time when it has passed, in place of that it has */ past?: string;
    /** what the group and its first field are called */ label?: string; first?: string; row?: string; cls?: string; /** once: how many days ahead */ far?: number; /** the next starts as short as they can be said */ brief?: boolean;
    onpick: (v: { cron: string } | { at: string }) => void; /** what stands in the fields now: `bad` — it does not read, or that time cannot be; `fresh` — it is typed there and not handed over */ onsays?: (kind: '' | 'bad' | 'never', fresh: boolean) => void; onclose?: () => void;
  } = $props();
  const uid = $props.id();
  // (the module that counts the next starts comes with whoever needs it first: a workflow has it, a room has not)
  onMount(() => { void logic.load(); });
  /** on a card the fields are as low as its rows */
  const sm = $derived(!!onclose);
  type Often = When['often'] | 'once'; type Field = 'time' | 'minute' | 'own' | 'date';
  const OFTEN = $derived<Often[]>(['daily', 'weekdays', 'weekend', 'weekly', 'hourly', ...(once ? ['once' as const] : []), 'own']);
  const when = $derived(readCron(cron)), single = $derived(once && !cron);
  /** the owner took "a schedule of your own" though what is there has a simple shape */
  let own = $state(false);
  const often = $derived<Often>(own ? 'own' : single ? 'once' : when.often);
  /** typed and not handed over yet, by the field; null — nothing is */
  let typed = $state.raw<Partial<Record<Field, string>> | null>(null);
  const two = (n: number) => String(n).padStart(2, '0'), time = $derived(single ? at.slice(11) : `${two(when.hour)}:${two(when.minute)}`), date = $derived(at.slice(0, 10));
  const field = (of: Field, now: string) => typed?.[of] ?? now;
  // (a room keeps what does not read in one field while the other is typed)
  const input = (of: Field, value: string) => { dropped = false; typed = { ...(once ? typed : {}), [of]: value }; };

  /** What the fields say now as a schedule; null — not to be read (an empty clock, a minute of 75), or it goes once. */
  const meant = $derived.by((): string | null => {
    const w = when, d = typed, now = cron; if (often === 'once') return null; if (!d) return now;
    if (d.own !== undefined) return d.own.trim().replace(/\s+/g, ' ');
    if (d.minute !== undefined) { const v = d.minute.trim(); return /^\d{1,2}$/.test(v) && Number(v) < 60 ? writeCron({ ...w, minute: Number(v) }) : null; }
    const m = /^(\d{2}):(\d{2})/.exec((d.time ?? '').trim()); return m ? writeCron({ ...w, hour: Number(m[1]), minute: Number(m[2]) }) : null;
  });
  /** …and as a time, for once: '' — a field is empty */
  const moment = $derived.by((): string => { const now = `${field('date', date).trim()} ${field('time', time).trim().slice(0, 5)}`; return often === 'once' && readAt(now) ? now : ''; });
  /** the next starts by it — null: the module is not up, and nothing is said of it here; the service says it in its own words */
  const next = $derived.by((): number[] | null => { void logic.ready; return meant ? nextStarts(meant, clock, 3) : null; });
  /** it is a schedule: by the service's own code, without its module by the look of it (`nextStarts` has one word for "no schedule" and for "never": asked apart) */
  const reads = $derived.by(() => { const up = logic.ready, c = meant; return c !== null && (up ? logic.cron(c, Date.now() / 1000, 1, [[0, 0]])?.valid !== false : looksLikeCron(c)); });
  /** a clock half typed says nothing yet; in a room it says what is wanted: nothing is saved while a field is empty */
  const half = $derived(!!typed && typed.own === undefined && Object.values(typed).some((v) => !v));
  const words = $derived.by((): { kind: '' | 'bad' | 'never'; text: string } => {
    const l = next, r = reads, o = off, h = half, p = fault, now = !typed; if (h && !once) return { kind: '', text: '' };
    if (once && r === false && typed && typed.own === undefined && often !== 'once') return { kind: 'bad', text: t(typed.minute !== undefined ? 'fl.z.minute' : 'fl.z.time') };
    if (often === 'once') { const no = atFault(moment, clock, far); return no === 'past' && now && past !== undefined ? { kind: '', text: past } : no ? { kind: 'bad', text: t(`fl.z.${no}`, { n: far }) } : { kind: '', text: o ? t('fl.z.whenOn', { next: atWords(moment, clock) }) : atWords(moment, clock) }; }
    if (p && now && (!r || !l?.length)) return p; if (!r) return { kind: 'bad', text: t('rt.cronBad') }; if (!l) return { kind: '', text: '' }; if (!l.length) return { kind: 'never', text: t('rt.cronNever') };
    // (of one that is switched off: what will be once it is on — these starts do not come by themselves)
    const then = startsWords(l, clock, brief); return { kind: '', text: o ? t('fl.z.whenOn', { next: then }) : then };
  });
  const zone = $derived(foreignZone(clock));
  $effect(() => { const k = words.kind, fresh = !!typed; untrack(() => onsays?.(k, fresh)); });

  /** What is typed is handed over, when it can be read; else it stands in its field with the words why it does not. */
  function save() {
    if (often === 'once') { const m = moment; if (!typed || !m) return; if (m !== at) onpick({ at: m }); typed = null; return; }
    const c = meant, r = reads; if (!typed || !c || !r) return; if (c !== cron) onpick({ cron: c }); own = own && readCron(c).often !== 'own' ? own : false; typed = null;
  }
  /** the field is left: a clock that does not read goes back to what it was, a schedule of one's own stays as typed, with the words */
  function leave() { save(); if (typed && typed.own === undefined && !once) typed = null; }
  /** (in a room the number is taken whole by the press: what he types is the new one, and does not stand behind the old) */
  const whole = (e: FocusEvent) => { if (once) (e.currentTarget as HTMLInputElement).select(); };
  /** the shape of a schedule at the time that is kept for once */
  function shape(): When { const d = single ? readAt(at) : null; return d ? { often: 'daily', hour: d.getUTCHours(), minute: d.getUTCMinutes(), day: d.getUTCDay() } : when; }
  function pick(v: Often) {
    typed = null;
    // (for once: the next start of what was there, else tomorrow at that time)
    if (v === 'once') { own = false; if (single) return; const s = nextStarts(cron, clock, 1)?.[0]; onpick({ at: s ? writeAt(s, clock) : `${writeAt(clock.now + 86_400, clock).slice(0, 10)} ${time}` }); return; }
    if (v === 'own') { own = true; if (single) onpick({ cron: writeCron(shape()) }); return; } own = false; const w = shape(), c = writeCron({ ...w, often: v }); if (c !== cron) onpick({ cron: c });
  }
  const keys = (e: KeyboardEvent) => { if (e.isComposing) return; if (e.key === 'Enter' && !(e.target instanceof HTMLSelectElement)) { e.preventDefault(); save(); } else if (e.key === 'Escape' && (typed || onclose)) { e.preventDefault(); e.stopPropagation(); dropped = true; typed = null; onclose?.(); } };
  /** the clock of a phone is a window of its own: closed with a time in it, that is the choice */
  const touch = typeof matchMedia === 'function' && matchMedia('(pointer: coarse)').matches;
  /** (Escape: what was typed is given up. A plain mark: while a component is being taken down its state still reads as it was before) */
  let dropped = false;
  onDestroy(() => { if (!dropped) untrack(save); });
  const days = $derived(Array.from({ length: 7 }, (_, i) => ({ v: (i + 1) % 7, name: new Date(Date.UTC(2024, 0, 1 + i)).toLocaleDateString(lang.locale, { weekday: 'long', timeZone: 'UTC' }) })));
</script>

<div class="fl-wh {cls}" class:fl-wh-box={!!onclose} role="group" aria-label={label} data-when-field>
  <div class={row}><label for="{uid}-o">{first}</label>
    <select class:sm id="{uid}-o" value={often} data-when="often" onchange={(e) => pick(e.currentTarget.value as Often)} onkeydown={keys}>{#each OFTEN as o (o)}<option value={o}>{t(`fl.f.${o}`)}</option>{/each}</select></div>
  {#if often === 'weekly'}
    <div class={row}><label for="{uid}-d">{t('fl.f.day')}</label>
      <select class:sm id="{uid}-d" value={String(when.day)} data-when="day" onchange={(e) => { typed = null; onpick({ cron: writeCron({ ...when, day: Number(e.currentTarget.value) }) }); }} onkeydown={keys}>{#each days as d (d.v)}<option value={String(d.v)}>{d.name}</option>{/each}</select></div>
  {/if}
  {#if often === 'once'}
    <div class={row}><label for="{uid}-a">{t('fl.f.date')}</label>
      <input class:sm id="{uid}-a" type="date" enterkeyhint="done" aria-invalid={words.kind === 'bad' ? 'true' : undefined} aria-describedby="{uid}-w" data-when="date"
        value={field('date', date)} oninput={(e) => input('date', e.currentTarget.value)} onchange={() => { if (touch) save(); }} onblur={leave} onkeydown={keys} /></div>
  {/if}
  {#if often === 'own'}
    <div class={row}><label for="{uid}-c">{t('fl.f.cron')}</label>
      <input class:sm id="{uid}-c" class="mono" type="text" maxlength={SIZE.cron} autocomplete="off" autocapitalize="off" spellcheck="false" enterkeyhint="done" placeholder="0 9 * * *" aria-invalid={words.kind === 'bad' ? 'true' : undefined} aria-describedby="{uid}-w" data-when="own"
        value={field('own', cron)} oninput={(e) => input('own', e.currentTarget.value)} onblur={leave} onkeydown={keys} /></div>
  {:else if often === 'hourly'}
    <div class={row}><label for="{uid}-m">{t('fl.f.minute')}</label>
      <input class:sm id="{uid}-m" type="number" inputmode="numeric" min="0" max="59" enterkeyhint="done" aria-invalid={words.kind === 'bad' ? 'true' : undefined} aria-describedby="{uid}-w" data-when="minute"
        value={field('minute', String(when.minute))} oninput={(e) => input('minute', e.currentTarget.value)} onfocus={whole} onblur={leave} onkeydown={keys} /></div>
  {:else}
    <div class={row}><label for="{uid}-t">{t('fl.f.time')}</label>
      <input class:sm id="{uid}-t" type="time" enterkeyhint="done" aria-invalid={words.kind === 'bad' ? 'true' : undefined} aria-describedby="{uid}-w" data-when="time"
        value={field('time', time)} oninput={(e) => input('time', e.currentTarget.value)} onchange={() => { if (touch) save(); }} onblur={leave} onkeydown={keys} /></div>
  {/if}
  <p class="hint" class:bad={words.kind === 'bad'} class:warn={words.kind === 'never'} id="{uid}-w" role="status" data-when-says={words.kind || 'next'}>{words.text}{#if zone}{words.text ? ' · ' : ''}{t('fl.f.zone', { zone })}{/if}</p>
</div>

<style>
  .fl-wh { display: grid; grid-template-columns: minmax(0, 1fr); gap: 10px; min-width: 0; }
  .fl-wh.fl-wh-box { padding: 10px 12px 12px; }
  .hint { margin: 0; min-height: 16px; font-size: 12px; line-height: 16px; color: var(--fg-3); overflow-wrap: anywhere; }
  .hint.warn { color: var(--warn-text); }
  .hint.bad { color: var(--bad-text); }
</style>
