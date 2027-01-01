<script lang="ts">
  // The window of one project: who it is on top, then the details ProjectCard draws for it (`compact`), a short help below.
  import { api, type ProjectView, type AppView } from './api';
  import ProjectCard from './ProjectCard.svelte';
  import { t } from './i18n.svelte';
  import AppIcon from './AppIcon.svelte';
  let { name, showIps = true }: { name: string; showIps?: boolean } = $props();
  let p = $state<ProjectView | null>(null);
  let caps = $state<string[]>([]);
  let error = $state('');
  async function load() {
    try { const [proj, apps] = await Promise.all([api.projects(), api.apps()]); p = proj.find(x => x.name === name) ?? null; caps = [...new Set(apps.filter(a => a.installed).flatMap(a => a.manifest.provides))]; error = p ? '' : t('project.notFound', { name }); }
    catch (e) { error = e instanceof Error ? e.message : String(e); }
  }
  $effect(() => { load(); const t = setInterval(load, 5000); return () => clearInterval(t); });
  const st = $derived(p?.workspace?.status);
  const stClass = $derived(st === 'running' ? 'ok' : !st || st === 'stopped' ? '' : st.startsWith('fail') || st.startsWith('unknown') ? 'bad' : 'warn');
</script>

{#if error}<div class="card perr">{error}</div>{/if}
{#if p}
  <div class="ppage">
    <div class="phead">
      <AppIcon icon={{ sys: 'project' }} size={46} status={st === 'running' ? 'ok' : 'off'} />
      <div class="ptext">
        <div class="pline"><h2>{p.name}</h2><span class="badge st {stClass}">{st ?? t('project.noWorkspace')}</span></div>
        <span class="muted">{p.spec.workspace.runtime}{p.spec.agents.length ? ` · ${p.spec.agents.join(', ')}` : ''}</span>
      </div>
    </div>
    <ProjectCard {p} {showIps} capabilitiesAvailable={caps} onchange={load} compact />
    <details class="phelp">
      <summary>{t('project.howTo')}</summary>
      <ul>
        <li>{@html t('project.help1')}</li>
        <li>{@html t('project.help2')}</li>
        <li>{@html t('project.help3')}</li>
      </ul>
    </details>
  </div>
{/if}

<style>
  .ppage { display: flex; flex-direction: column; gap: calc(16px * var(--sp)); }
  .perr { border-color: var(--bad); overflow-wrap: anywhere; }
  .phead { display: flex; align-items: center; gap: 14px; --icon-ring: var(--panel); }
  .ptext { min-width: 0; display: flex; flex-direction: column; gap: 2px; }
  .pline { display: flex; align-items: center; flex-wrap: wrap; gap: 4px 10px; }
  .pline h2 { margin: 0; font-size: 1.35rem; line-height: 1.2; overflow-wrap: anywhere; }
  .ptext .muted { overflow-wrap: anywhere; }
  .phelp { border-top: 1px solid var(--card-line); padding-top: calc(12px * var(--sp)); color: var(--muted); font-size: .87rem; }
  .phelp summary { font-weight: 600; color: var(--ink); font-size: .92rem; }
  .phelp ul { margin: calc(8px * var(--sp)) 0 0; padding-left: 18px; display: flex; flex-direction: column; gap: 4px; line-height: 1.45; }
</style>
