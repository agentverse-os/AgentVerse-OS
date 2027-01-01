<script lang="ts">
  // The "Projects" window: a line on top (how many run, a new project), the form of a new project and the list — one row per
  // project (ProjectCard), those that run first. The columns of the list are set in ProjectCard, next to the cells.
  import { api, type ProjectView, type AppView, type Runtime } from './api';
  import ProjectCard from './ProjectCard.svelte';
  import Dropdown from './Dropdown.svelte';
  import { t } from './i18n.svelte';
  let { showIps = true }: { showIps?: boolean } = $props();
  let projects = $state<ProjectView[]>([]);
  let apps = $state<AppView[]>([]);
  let loaded = $state(false);
  let busy = $state<Record<string, string>>({});
  let error = $state('');
  let creating = $state(false);
  let form = $state({ project: '', description: '', runtime: 'incus-nesting' as Runtime, cpu: 2, memory: 4, home: 50, capabilities: [] as string[] });

  // the memory of the host, to say whether the limits of what runs fit into it
  let hostMem = $state(0);
  async function load() {
    try { [projects, apps] = await Promise.all([api.projects(), api.apps()]); error = ''; loaded = true; } catch (e) { error = e instanceof Error ? e.message : String(e); }
    api.monitor().then(m => hostMem = m.host.mem_total).catch(() => {});
  }
  async function run(key: string, label: string, f: () => Promise<unknown>) {
    busy = { ...busy, [key]: label };
    try { await f(); error = ''; } catch (e) { error = e instanceof Error ? e.message : String(e); } finally { const { [key]: _, ...rest } = busy; busy = rest; await load(); }
  }
  $effect(() => { load(); const t = setInterval(load, 5000); return () => clearInterval(t); });

  const capabilitiesAvailable = $derived([...new Set(apps.filter(a => a.installed).flatMap(a => a.manifest.provides))]);
  // two groups: everything that is not plainly stopped (it runs, starts, has failed) comes first
  const idle = (p: ProjectView) => !p.workspace || p.workspace.status === 'stopped';
  const active = $derived(projects.filter(p => !idle(p)));
  const stopped = $derived(projects.filter(idle));
  // Memory limits of the workspaces that run, against the memory of the host. Every workspace may grow to its limit, so
  // limits that add up to more than the host has are a promise the host cannot keep: one workspace at its limit once
  // left the host without memory. The spec says GiB ("10GiB" or 10); the watch reports the limit in bytes.
  const GIB = 1024 ** 3;
  const limitOf = (p: ProjectView) => p.workspace?.memory?.limit || (Number(String(p.spec.workspace.memory).replace(/GiB$/, '')) || 0) * GIB;
  const limits = $derived(projects.filter(p => p.workspace?.status === 'running').reduce((sum, p) => sum + limitOf(p), 0));
  const over = $derived(hostMem > 0 && limits > hostMem);
  // GiB with one decimal and no ".0" ("18", "20.6"): the unit is said once, after the second figure
  const gb = (n: number) => { const v = n / GIB; return v >= 100 ? String(Math.round(v)) : v.toFixed(1).replace(/\.0$/, ''); };
  // one list for both groups: a row keeps its state (open details, an edit in progress) when its project changes the group
  type Row = { key: string; title: string; p?: undefined } | { key: string; p: ProjectView; title?: undefined };
  const rows = $derived<Row[]>([
    ...(active.length ? [{ key: ':active', title: t('project.groupRunning') }, ...active.map(p => ({ key: p.name, p }))] : []),
    ...(stopped.length ? [{ key: ':stopped', title: t('project.groupStopped') }, ...stopped.map(p => ({ key: p.name, p }))] : []),
  ]);
  function create() {
    run('new', t('project.creating'), async () => {
      await api.applyProject({ schema: 1, project: form.project.trim(), description: form.description.trim() || undefined, workspace: { runtime: form.runtime, cpu: form.cpu, memory: form.memory, home: form.home }, agents: ['claude-code', 'codex'], capabilities: form.capabilities });
      creating = false; form.project = ''; form.description = ''; form.capabilities = [];
    });
  }
</script>

<div class="projects">
  <div class="ptop">
    <div class="psum">
      {#if projects.length}<span class="pcount"><b>{active.length}</b> {t('project.sumRunning')}<span class="sep">·</span><b>{stopped.length}</b> {t('project.sumStopped')}</span>{/if}
      {#if hostMem && limits}<span class="plim" class:over title={t('project.limitsHint')}>{t('project.limits')}{' '}<span class="pfig">{t('project.memOf', { used: gb(limits), limit: `${gb(hostMem)} ${t('unit.GB')}` })}</span>{#if over}{' '}{t('project.limitsOver')}{/if}</span>{/if}
    </div>
    <button class="primary" onclick={() => creating = !creating}>{creating ? t('common.cancel') : t('project.new')}</button>
  </div>
  {#if error}<div class="card perr">{error}</div>{/if}

  {#if creating}
    <div class="card pnew">
      <div class="pform">
        <label class="fld wide"><span>{t('project.fName')}</span><input placeholder={t('project.namePlaceholder')} autocapitalize="off" autocomplete="off" spellcheck="false" bind:value={form.project} /></label>
        <div class="fld wide"><span>{t('project.fRuntime')}</span>
          <Dropdown bind:value={form.runtime} ariaLabel="runtime" options={[{ value: 'incus-nesting', label: t('project.runtimeNesting') }, { value: 'incus', label: t('project.runtimeIncus') }, { value: 'incus-vm', label: t('project.runtimeVm') }]} style="width: 100%" />
        </div>
        <label class="fld"><span>CPU</span><input type="number" min="1" max="32" bind:value={form.cpu} /></label>
        <label class="fld"><span>{t('project.fRam')}</span><input type="number" min="2" max="128" bind:value={form.memory} /></label>
        <label class="fld"><span>{t('project.fDisk')}</span><input type="number" min="0" max="2000" bind:value={form.home} /></label>
        <label class="fld full"><span>{t('project.description')}</span><textarea class="desc" rows="2" aria-label={t('project.description')} placeholder={t('project.descriptionPlaceholder')} bind:value={form.description}></textarea></label>
        <div class="fld full"><span>{t('project.secAccess')} · capabilities</span>
          <div class="capset">
            {#each capabilitiesAvailable as cap}<label class="cap"><input type="checkbox" value={cap} bind:group={form.capabilities} /><span>{cap}</span></label>{/each}
            {#if !capabilitiesAvailable.length}<span class="muted">{t('project.noProviders')}</span>{/if}
          </div>
        </div>
      </div>
      <div class="pnewfoot">
        <p class="muted">{t('project.createHintBefore')} <code>projects/{form.project || '<name>'}/project.yaml</code>{t('project.createHintAfter')}</p>
        <button class="primary" disabled={!form.project.trim() || !!busy['new']} onclick={create}>{busy['new'] ?? t('project.create')}</button>
      </div>
    </div>
  {/if}

  <div class="plist">
    {#each rows as r, i (r.key)}
      {#if r.p}
        <ProjectCard p={r.p} {showIps} {capabilitiesAvailable} onchange={load} />
      {:else}
        <!-- the first heading names the columns as well -->
        <div class="pgroup" class:first={i === 0}><span class="gt">{r.title}</span>{#if i === 0}<span class="gl">{t('project.fResources')}</span><span class="gl">{t('sys.agents')}</span>{/if}</div>
      {/if}
    {/each}
  </div>
  {#if loaded && !projects.length}<div class="card muted">{t('project.none')}</div>{/if}
</div>

<style>
  .projects { display: flex; flex-direction: column; gap: calc(12px * var(--sp)); }
  .ptop { display: flex; align-items: center; justify-content: space-between; gap: 8px 12px; min-height: 34px; }
  .ptop > button { flex: none; }
  .psum { display: flex; flex-wrap: wrap; align-items: baseline; gap: 2px 18px; flex: 1 1 0; min-width: 0; color: var(--muted); font-size: .92rem; font-variant-numeric: tabular-nums; }
  .pcount, .pfig { white-space: nowrap; }   /* a line breaks between the phrases, never inside the figures */
  .psum b { color: var(--ink); font-weight: 600; }
  .psum .sep { margin: 0 .5em; opacity: .6; }
  .plim.over { color: var(--warn); font-weight: 600; }
  .perr { border-color: var(--bad); overflow-wrap: anywhere; }

  /* a heading of a group; where it stands on the grid of the list is set in ProjectCard, with the columns */
  .pgroup { margin-top: calc(8px * var(--sp)); font-size: .74rem; font-weight: 600; letter-spacing: .06em; text-transform: uppercase; color: var(--muted); }
  .pgroup.first { margin-top: 0; }
  .pgroup .gl { font-weight: 500; opacity: .8; white-space: nowrap; overflow: hidden; text-overflow: ellipsis; }

  /* the form of a new project: labelled fields on a grid */
  .pnew { display: flex; flex-direction: column; gap: calc(12px * var(--sp)); }
  .pform { display: grid; grid-template-columns: repeat(7, minmax(0, 1fr)); gap: calc(10px * var(--sp)) calc(12px * var(--sp)); align-items: end; }
  .fld { display: flex; flex-direction: column; gap: 4px; min-width: 0; }
  .fld > span { font-size: .78rem; color: var(--muted); }
  .fld input, .fld textarea { width: 100%; box-sizing: border-box; }
  .fld.wide { grid-column: span 2; }
  .fld.full { grid-column: 1 / -1; }
  .desc { display: block; resize: vertical; }
  .capset { display: flex; flex-wrap: wrap; gap: calc(6px * var(--sp)) calc(14px * var(--sp)); align-items: center; min-height: 28px; }
  .cap { display: inline-flex; align-items: center; gap: 7px; cursor: pointer; font-family: ui-monospace, "JetBrains Mono", Menlo, Consolas, monospace; font-size: .88rem; }
  .pnewfoot { display: flex; align-items: center; gap: 10px 16px; flex-wrap: wrap; justify-content: flex-end; }
  .pnewfoot p { margin: 0; flex: 1 1 320px; min-width: 0; overflow-wrap: anywhere; }
  @container (max-width: 760px) {
    .pform { grid-template-columns: repeat(3, minmax(0, 1fr)); }
    .fld.wide { grid-column: 1 / -1; }
  }
</style>
