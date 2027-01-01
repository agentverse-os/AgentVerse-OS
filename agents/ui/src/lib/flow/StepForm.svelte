<!-- The settings of a step as a page: its name, its fields — the list a card has, each with its meaning and its fault under it —, then what can be done with it:
     earlier, later, a copy, the arrows, delete. Everything is the scheme's at once and saves by itself. The page around it — "‹", the kind, "Undo" — is the
     host's; so is going away from a step that is not there any more: here only a line says it. -->
<script lang="ts">
  import { onDestroy } from 'svelte';
  import BotAvatar from '../BotAvatar.svelte';
  import Icon from '../Icon.svelte';
  import { oneLine, kindWord, SIZE, stepName } from '../flowsLite';
  import { t } from '../i18n';
  import { radioKeys } from '../radioKeys';
  import { backs, exitsOf, into, keyOf, MAX, stepOf, swapWith, type Exit, type Step } from './graph';
  import { knows, type OpenFlow } from './open.svelte';
  import { afterAt, connectAt, faultsOf, partsOf, returnAt, returnItems, tellUndo, type Row } from './parts.svelte';
  import { backTo, restWords, upToWords } from './say';
  import HookField from './HookField.svelte';
  import RingForm from './RingForm.svelte';
  import TextField from './TextField.svelte';
  import WatchField from './WatchField.svelte';
  import WhenField from './WhenField.svelte';
  /** `onstep` — another step takes this one's place on the page (its copy); a host that does not take it: the page shows the copy itself. `upright` — the steps stand one under another there: earlier is up, later is down */
  let { f, id, upright = false, onclose, onstep }: { f: OpenFlow; id: string; upright?: boolean; onclose: () => void; onstep?: (id: string) => void } = $props();
  const uid = $props.id();
  /** the copy shown in place of `id`, while the host still names `id` */
  let copy = $state.raw<{ of: string; id: string } | null>(null);
  const key = $derived(copy?.of === id ? copy.id : id);
  const s = $derived.by((): Step | null => { const g = f.graph, k = key; return g ? stepOf(g, k) : null; });
  const parts = $derived(s ? partsOf(f, s) : []), faults = $derived(s ? faultsOf(f, s, parts) : new Map<string, string>());
  const locked = $derived(!!f.locked);
  /** the last name it had, for the line when it is gone */
  let named = $state(''); $effect(() => { const x = s; if (x) named = stepName(x); });

  // ---- the name: one line; what is typed stands while the caret is in it
  let name = $state<string | null>(null);
  function rename(v: string) { name = v; f.set(key, { name: v.slice(0, SIZE.name) }, true); }
  function leaveName() { const v = name; name = null; if (v === null) return; const fine = oneLine(v, SIZE.name); if (s && fine !== s.name) f.set(key, { name: fine }, true); f.seal(); }
  onDestroy(leaveName);   // (the page has gone with the caret in it: not every browser says that a field is left then)

  // ---- what can be done with it
  const swap = (to: 'earlier' | 'later'): string => { const g = f.graph; if (!g || !s) return ''; const w = swapWith(g, key, to); return typeof w === 'string' ? t(w === 'send' ? 'fl.no.send' : `fl.m.${w}`) : ''; };
  const early = $derived(swap('earlier')), late = $derived(swap('later')), full = $derived((f.graph?.steps.length ?? 0) >= MAX.steps ? t('fl.no.steps') : '');
  const ends = $derived(s ? exitsOf(s.kind) : []);
  /** "After it": the arrows back that leave it, each with its two fields; and an end that has none may get one — to a step that stands before */
  const rings = $derived.by(() => { const g = f.graph, k = key; return g ? backs(g).filter((a) => a.from === k) : []; });
  const goes = $derived.by(() => { const on = knows('rounds'), l = ends, r = rings; return !on || s?.kind === 'start' ? [] : l.filter((e) => !r.some((a) => a.exit === e)); });
  const noBack = (e: Exit): string => { const l = returnItems(f, key, e); return !l.length ? t('fl.no.before') : l.every((x) => x.disabled) ? l[0].hint ?? '' : ''; };
  /** nothing leads to it: the first thing to be done with it is a place in the scheme */
  const loose = $derived(!!f.graph && !into(f.graph, key).length);
  function twin() { const r = f.copy(key); if (!('id' in r)) return; if (onstep) onstep(r.id); else copy = { of: id, id: r.id }; }
  function remove() { const step = s ? stepName(s) : ''; f.remove(key); if (f.graph && stepOf(f.graph, key)) return; tellUndo(f, t('fl.c.deleted', { step })); onclose(); }
  const two = (r: Row) => (r.key === 'mode' || r.key === 'how' || r.key === 'chat') && !r.still && r.choices?.length === 2;
  /** a choice of two that cannot be taken says why under them, before it is pressed */
  const barred = (r: Row) => (r.choices ?? []).filter((c) => c.off && !c.on && c.hint).map((c) => `${c.label} — ${c.hint}`).join('. ');
</script>

{#snippet fault(k: string)}{#if faults.get(k)}<p class="hint warn" data-fault={k || 'step'}>{faults.get(k)}</p>{/if}{/snippet}
{#snippet act(icon: string, label: string, why: string, on: (e: MouseEvent & { currentTarget: HTMLElement }) => void, mark: string, more: { danger?: boolean; menu?: boolean } = {})}
  <button class="ghost fl-row" class:danger={more.danger} data-act={mark} aria-disabled={why || locked ? 'true' : undefined} aria-haspopup={more.menu ? 'menu' : undefined} onclick={(e) => { if (!why && !locked) on(e); }}><Icon name={icon} /><span class="fl-do-l">{label}</span>{#if why}<span class="fl-why">{why}</span>{/if}</button>
{/snippet}

{#if !s}
  {#if f.ready}<p class="muted sm" role="status">{t('fl.c.deleted', { step: named || t('fl.k.agent') })}</p>{/if}
{:else}
  <div class="fl-form" data-step-form={key} data-kind={s.kind}>
    {@render fault('')}
    <fieldset disabled={locked}>
      <div class="fl-f"><label for="{uid}-n">{t('fl.f.name')}</label>
        <input id="{uid}-n" type="text" maxlength={SIZE.name} placeholder={kindWord(s.kind)} autocomplete="off" enterkeyhint="done" data-part="name" value={name ?? s.name ?? ''}
          onfocus={(e) => { name = e.currentTarget.value; }} oninput={(e) => rename(e.currentTarget.value)} onblur={leaveName} onkeydown={(e) => { if ((e.key === 'Enter' || e.key === 'Escape') && !e.isComposing) { e.preventDefault(); e.currentTarget.blur(); } }} /></div>
      {#each parts as p (p.t === 'when' ? 'when' : p.key)}
        {#if p.t === 'text'}
          <div class="fl-f">{#key key}<TextField {f} {s} text={p} page />{/key}
            {@render fault(p.key)}{#if !faults.get(p.key) && s.kind === 'ask'}<p class="hint">{restWords(s, f)}</p>{/if}</div>
        {:else if p.t === 'when'}
          <div class="fl-f" data-part="when" data-when-of={p.of}>{#key key}{#if p.of === 'watch'}<WatchField {f} {s} />{:else if p.of === 'hook'}<span class="fl-l">{p.label}</span><HookField {f} />{:else}<WhenField {f} {s} />{/if}{/key}{@render fault('when')}</div>
          {#if p.of !== 'time'}<p class="hint" data-heard>{restWords(s, f)}</p>{/if}
        {:else}
          <div class="fl-f" data-field={p.key}><span class="fl-l" id="{uid}-{p.key}">{p.label}</span>
            {#if two(p)}
              <div class="seg" role="radiogroup" tabindex="-1" aria-labelledby="{uid}-{p.key}" onkeydown={radioKeys}>
                {#each p.choices ?? [] as c (c.id)}<button type="button" role="radio" class:active={c.on} aria-checked={c.on} tabindex={c.on || !p.choices?.some((x) => x.on) ? 0 : -1} disabled={c.off && !c.on} data-part={c.on ? p.key : undefined} data-choice={c.id} onclick={() => { if (!c.on) c.pick(); }}>{c.label}</button>{/each}
              </div>
            {:else if p.still}<p class="fl-still">{p.words}</p>
            {:else}<button type="button" class="field pick fl-pick" class:bad={p.bad} data-part={p.key} aria-labelledby="{uid}-{p.key} {uid}-{p.key}-w" aria-haspopup={p.key === 'engine' ? 'dialog' : 'menu'} onclick={(e) => p.open(e.currentTarget)}>{#if p.face}<BotAvatar avatar={p.face} size={22} />{:else}<Icon name={p.icon} size="s" />{/if}<span class="fl-w" id="{uid}-{p.key}-w">{p.words}</span><Icon name="chevD" size="s" /></button>{/if}
            {#if p.hint && !(p.bad && faults.get(p.key))}<p class="hint" class:warn={(p.bad && two(p)) || p.risk} data-means={p.key}>{p.hint}</p>{/if}
            {#if two(p) && barred(p)}<p class="hint">{barred(p)}</p>{/if}
            {@render fault(p.key)}</div>
        {/if}
      {/each}
    </fieldset>
    {#if rings.length || goes.length}
      <section class="fl-then" data-then aria-label={t('fl.f.then')}><h3>{t('fl.f.then')}</h3>
        {#each rings as a (keyOf(a))}<div class="card-s fl-ring-s" data-ring-of={keyOf(a)}><p class="fl-ring-h"><span aria-hidden="true">↺</span><b>{a.exit ? `${t(`fl.sp.${a.exit}`)}: ` : ''}{backTo(f.graph, a)}</b><span class="fl-ring-n">{upToWords(a)}</span></p><RingForm {f} {a} /></div>{/each}
        {#if goes.length}<div class="card-s fl-do">{#each goes as e (e)}{@render act('undo', t(e === 'yes' ? 'fl.m.backYes' : e === 'no' ? 'fl.m.backNo' : 'fl.m.back'), noBack(e), (ev) => returnAt(ev.currentTarget, f, key, e), `back${e}`, { menu: true })}{/each}</div>{/if}
      </section>
    {/if}
    {#if s.kind !== 'start'}
      <div class="card-s fl-do" role="group" aria-label={stepName(s)}>
        {#if loose}{@render act('cornerUp', t('fl.m.after'), '', (ev) => afterAt(ev.currentTarget, f, key), 'after', { menu: true })}{/if}
        {@render act(upright ? 'chevU' : 'chevronLeft', t('fl.m.earlier'), early, () => f.swap(key, 'earlier'), 'earlier')}
        {@render act(upright ? 'chevD' : 'chevronRight', t('fl.m.later'), late, () => f.swap(key, 'later'), 'later')}
        {@render act('copy', t('fl.m.copy'), full, twin, 'copy')}
        {#each ends as e (e)}{@render act('arrowUR', t(e === 'yes' ? 'fl.m.connectYes' : e === 'no' ? 'fl.m.connectNo' : 'fl.m.connect'), '', (ev) => connectAt(ev.currentTarget, f, key, e), `connect${e}`, { menu: true })}{:else}{@render act('arrowUR', t('fl.m.connect'), t('fl.no.send'), () => {}, 'connect')}{/each}
        {@render act('trash', t('fl.m.del'), '', remove, 'del', { danger: true })}
      </div>
    {/if}
  </div>
{/if}

<style>
  .fl-form { display: grid; grid-template-columns: minmax(0, 1fr); gap: 18px; min-width: 0; align-content: start; }
  fieldset { display: grid; grid-template-columns: minmax(0, 1fr); gap: 14px; min-width: 0; margin: 0; padding: 0; border: 0; }
  .fl-form :global(.hint) { margin: 0; font-size: 12px; line-height: 16px; color: var(--fg-3); overflow-wrap: anywhere; }
  .fl-form :global(.hint.warn) { color: var(--warn-text); }
  /* a list to choose from, as a field looks: 44 px, its words may take two lines (`pick` — the two schemes that dress every button leave it a field) */
  .fl-pick { justify-content: flex-start; gap: 8px; width: 100%; height: auto; min-height: 44px; padding: 8px 10px; font-weight: 400; font-size: 14px; line-height: 20px; text-align: left; white-space: normal; background: var(--bg-4); }
  .fl-pick .fl-w { flex: 1 1 auto; min-width: 0; overflow-wrap: anywhere; }
  .fl-pick > :global(svg) { color: var(--fg-3); }
  .fl-pick.bad .fl-w { color: var(--warn-text); }
  @media (pointer: coarse) { .fl-pick { font-size: 16px; } }
  .fl-still { margin: 0; padding: 11px 0; font-size: 13px; line-height: 20px; color: var(--warn-text); }
  .seg { display: grid; grid-auto-flow: column; grid-auto-columns: minmax(0, 1fr); width: 100%; }
  /* (in the light theme the chosen half of a switch is a shade the eye does not find: here it is what an agent may do) */
  .seg button.active { background: var(--bg-2); box-shadow: var(--shadow-1), 0 0 0 1px var(--line-3); }
  .seg button { height: auto; min-height: 36px; padding: 4px 8px; font-size: 13.5px; white-space: normal; }
  .fl-do { overflow: hidden; }
  .fl-then { display: grid; grid-template-columns: minmax(0, 1fr); gap: 8px; } .fl-then h3 { margin: 0; font-size: 12.5px; font-weight: 400; color: var(--fg-3); }
  .fl-ring-s { display: grid; grid-template-columns: minmax(0, 1fr); gap: 12px; padding: 12px; } .fl-ring-h { display: flex; flex-wrap: wrap; align-items: baseline; gap: 2px 8px; margin: 0; font-size: 14px; line-height: 20px; overflow-wrap: anywhere; } .fl-ring-h b { min-width: 0; font-weight: 600; } .fl-ring-h > span:first-child { color: var(--accent-text); } .fl-ring-n { font-size: 12.5px; color: var(--fg-3); }
  .fl-do > :global(.fl-row:not(.danger, [aria-disabled="true"])) { color: var(--fg-1); }
  .fl-do > :global(.fl-row[aria-disabled="true"] > svg) { opacity: .55; }
  .fl-do > :global(.fl-row + .fl-row) { border-top: 1px solid var(--line-1); border-radius: 0; }
  .fl-do :global(.fl-do-l) { flex: 0 1 auto; min-width: 0; }
  .fl-do :global(.fl-why) { flex: 1 1 0; min-width: 40%; font-size: 12px; line-height: 16px; color: var(--fg-3); text-align: right; }
  /* the menus of this section keep the whole reason of what is dim, and what each word of the rights means: under the name, as on a phone (app.css cuts a hint at 300 px on one line) */
  :global(.app:has(.flows-main) ~ .menu) { max-width: min(340px, calc(100vw - 16px - var(--sal) - var(--sar))); }
  :global(.app:has(.flows-main) ~ .menu .mi) { position: relative; flex-wrap: wrap; gap: 0 10px; padding-right: 28px; white-space: normal; }
  :global(.app:has(.flows-main) ~ .menu .mi .k) { flex-basis: 100%; max-width: none; margin-left: 0; white-space: normal; line-height: 1.35; }
  :global(.app:has(.flows-main) ~ .menu .mi:has(> .i) > .k) { padding-left: 26px; } :global(.app:has(.flows-main) ~ .menu .mi:has(> .bot-ava) > .k) { padding-left: 32px; }
  :global(.app:has(.flows-main) ~ .menu .mi.on::after) { position: absolute; right: 10px; top: 8px; margin: 0; }
</style>
