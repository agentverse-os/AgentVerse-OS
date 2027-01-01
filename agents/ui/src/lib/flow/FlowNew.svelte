<!-- A new workflow: where it works and what it begins with — three examples and an empty one. A press on one makes it and opens it; a refusal stands over the
     examples, and what was chosen stays. The workspace cannot be changed later: every run, chat and sign-in of the workflow belongs to it. -->
<script lang="ts">
  import { onDestroy, untrack } from 'svelte';
  import Icon from '../Icon.svelte';
  import { lang, t } from '../i18n';
  import { data, ui } from '../state.svelte';
  import { refusalWords } from '../flowsLite';
  import { flows } from './open.svelte';
  import { nav } from './nav.svelte';
  import { build, EXAMPLES, LANGUAGE, type ExampleId } from './examples';
  import { wsDown } from './say';
  import DirField from './DirField.svelte';
  import FlowMini from './FlowMini.svelte';
  import { pressed } from './press';
  const uid = $props.id();
  // (the rights of the engines and the names that are taken come with the list)
  $effect(() => flows.watch());

  /** the workspace of the bot that is open, else the first that runs, else the first there is */
  const first = (): string => { const own = data.bot(ui.botSel)?.workspace; return data.projects.find((p) => p.name === own)?.name ?? data.running[0]?.name ?? data.projects[0]?.name ?? ''; };
  let picked = $state(''), dir = $state(''), busy = $state<ExampleId | ''>(''), no = $state('');
  const ws = $derived(data.projects.some((p) => p.name === picked) ? picked : first());
  // what is installed there: an example is made for the engines the workspace has
  $effect(() => { const w = ws, up = data.project(w)?.status === 'running'; if (w && up) untrack(() => void data.loadEngines(w)); });

  /** what each example is made of; the engines and the words of its steps are of no matter for that */
  const looks = new Map(EXAMPLES.map((x) => [x.id, build(x.id, { engines: ['claude'], rights: {}, t: (k) => k, language: '' }).graph]));
  /** "Workflow 3": the first number nobody has */
  function number(): number { const have = new Set(flows.rows.map((r) => r.name)); let n = flows.rows.length + 1; while (have.has(t('fl.n.name', { n }))) n++; return n; }
  /** (left before the service has answered: the workflow is made, and is found in the list) */
  let here = true; onDestroy(() => { here = false; });
  async function make(id: ExampleId) {
    if (busy || !ws) return; busy = id; no = '';
    try {
      if (data.project(ws)?.status === 'running') await data.loadEngines(ws);
      const { name, graph } = build(id, { engines: flows.engines(ws), rights: flows.rights, t, language: LANGUAGE[lang.lang], n: number() });
      const f = await flows.create({ name, workspace: ws, dir, graph }); if (here) nav.to({ flow: f.id }, 'swap');
    } catch (e) { no = refusalWords(e, ws); } finally { busy = ''; }
  }
</script>

<main class="main flows-main" data-flow-page="new">
  <div class="top fl-top"><button class="icon ghost" aria-label={t('fl.back')} title={t('fl.back')} data-flow-back onclick={nav.up}><Icon name="chevronLeft" /></button><h1 class="ell">{t('fl.new')}</h1></div>
  <div class="content page"><div class="fl-new">
    {#if data.ws && !data.projects.length}<p class="muted">{t('fl.n.wsNone')}</p>
    {:else}
      <div class="fl-two">
        <div class="fl-f"><label for="{uid}-ws">{t('fl.n.ws')}</label>
          <select id="{uid}-ws" data-flow-ws value={ws} onchange={(e) => { picked = e.currentTarget.value; dir = ''; }}>{#each data.projects as p (p.name)}<option value={p.name}>{wsDown(p.name) ? t('fl.n.wsStopped', { ws: p.name }) : p.name}</option>{/each}</select>
          <p class="hint">{t('fl.n.wsHint')}</p></div>
        {#key ws}<DirField {ws} value={dir} onchange={(d) => { dir = d; }} />{/key}
      </div>
      <h2 class="h-sec">{t('fl.n.pick')}</h2>
      {#if no}<div class="fl-no" role="alert"><span>{no}</span></div>{/if}
      <div class="fl-tiles">
        {#each EXAMPLES as x (x.id)}
          <div class="card-s fl-tile" role="button" tabindex="0" data-example={x.id} aria-disabled={!!busy || !ws || undefined} onclick={() => void make(x.id)} onkeydown={pressed(() => void make(x.id))}>
            <span class="fl-tile-i"><FlowMini graph={looks.get(x.id)!} />{#if busy === x.id}<i class="fl-spin"></i>{/if}</span>
            <span class="fl-tile-w"><b>{t(`fl.x.${x.id}`)}</b><span>{t(`fl.x.${x.id}Text`)}</span>{#if x.timed}<small>{t('fl.n.off')}</small>{/if}</span>
          </div>
        {/each}
      </div>
    {/if}
  </div></div>
</main>

<style>
  .content.page > .fl-new { max-width: 720px; display: grid; grid-template-columns: minmax(0, 1fr); gap: 14px; }
  .fl-new .h-sec { margin: 8px 0 -4px; }
  .fl-two { display: grid; grid-template-columns: minmax(0, 1fr); gap: 14px; }
  .fl-tiles { display: grid; grid-template-columns: minmax(0, 1fr); gap: 10px; }
  .fl-tile { min-height: 88px; display: grid; grid-template-columns: minmax(0, 1fr); align-content: start; gap: 9px; padding: 12px 14px; cursor: pointer; } .fl-tile:active { background: var(--bg-3); }
  @media (hover: hover) { .fl-tile:hover { border-color: var(--line-3); } }
  .fl-tile[aria-disabled="true"] { opacity: .6; cursor: default; }
  .fl-tile-i { display: flex; align-items: center; justify-content: space-between; min-height: 21px; color: var(--accent-text); }
  .fl-tile-w { min-width: 0; display: grid; gap: 2px; font-weight: 400; } .fl-tile-w b { font-size: 14px; font-weight: 600; line-height: 20px; } .fl-tile-w > span { font-size: 12.5px; line-height: 17px; color: var(--fg-2); overflow-wrap: anywhere; } .fl-tile-w small { font-size: 12px; line-height: 16px; color: var(--fg-3); }
  /* (a page of a book is as narrow as a phone) */
  @media (min-width: 600px) { :global(:root:not([data-span])) :is(.fl-tiles, .fl-two) { grid-template-columns: repeat(2, minmax(0, 1fr)); } .fl-two { align-items: start; } }
</style>
