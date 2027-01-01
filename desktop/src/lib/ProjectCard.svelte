<script lang="ts">
  // A project in the "Projects" list — one row with aligned columns (who, resources, agents, actions) and the details that
  // open under it — and the same details, always open, in the window of a single project (`compact`).
  import { api, type ProjectView } from './api';
  import { wm } from './windows.svelte';
  import { t, tn, fmt } from './i18n.svelte';
  import Dropdown from './Dropdown.svelte';
  import AppIcon from './AppIcon.svelte';
  import Glyph from './Glyph.svelte';
  let { p, showIps = true, capabilitiesAvailable = [], onchange, compact = false }: { p: ProjectView; showIps?: boolean; capabilitiesAvailable?: string[]; onchange?: () => void; compact?: boolean } = $props();
  let busy = $state('');
  let error = $state('');
  let open = $state(false);
  let editing = $state(false);
  let edit = $state({ cpu: 2, memory: 4, description: '' });
  const ws = $derived(p.workspace);
  const running = $derived(ws?.status === 'running');
  const mem = $derived(running ? ws?.memory ?? null : null);
  const memPct = $derived(mem && mem.limit > 0 ? Math.min(100, Math.round((mem.used / mem.limit) * 100)) : 0);
  // memory in GiB with one decimal and no ".0" ("7.1", "8"); the unit is said once: "7.1 of 8 GB"
  const gib = (n: number) => { const v = n / 1024 ** 3; return v >= 100 ? String(Math.round(v)) : v.toFixed(1).replace(/\.0$/, ''); };
  const memUsed = $derived(mem ? `${gib(mem.used)} ${t('unit.GB')}` : '');
  const memText = $derived(mem ? (mem.limit > 0 ? t('project.memOf', { used: gib(mem.used), limit: `${gib(mem.limit)} ${t('unit.GB')}` }) : memUsed) : '');
  const memLabel = $derived(mem?.state === 'stalled' ? t('project.memStalled') : mem?.state === 'tight' ? t('project.memTight') : '');
  // the spec says "4GiB" or 4: printed with the same unit names as every other size on the Desktop
  const size = (v: string | number) => { const n = Number(String(v).replace(/GiB$/, '')); return Number.isFinite(n) ? `${n} ${t('unit.GB')}` : String(v); };
  const resources = $derived(`${p.spec.workspace.cpu} CPU · ${size(p.spec.workspace.memory)}`);
  const toggle = () => (open = !open);
  const onKey = (e: KeyboardEvent) => { if (e.key === 'Enter' || e.key === ' ') { e.preventDefault(); toggle(); } };
  async function run(label: string, f: () => Promise<unknown>) {
    busy = label;
    try { await f(); error = ''; } catch (e) { error = e instanceof Error ? e.message : String(e); } finally { busy = ''; onchange?.(); }
  }
  function statusClass(s?: string | null) { return s === 'running' ? 'ok' : s === 'stopped' ? '' : s?.startsWith('fail') || s?.startsWith('unknown') ? 'bad' : 'warn'; }
  function startEdit() { editing = true; edit = { cpu: p.spec.workspace.cpu, memory: Number(String(p.spec.workspace.memory).replace(/GiB$/, '')), description: p.spec.description ?? '' }; }
  function terminalUrl() { return ws ? `${ws.url}/terminal` : ''; }
  const caps = $derived([...new Set([...capabilitiesAvailable, ...p.spec.capabilities])].sort());
  // what the project tried past the rules of its network: counted, or refused; and until when that is only a trial
  const netLine = $derived.by(() => {
    const n = p.net;
    if (!n || (n.mode === 'off' && !n.trial_until)) return '';
    const tries = `${n.counts.full ? '≥ ' : ''}${fmt.number(n.counts.tailnet + n.counts.private + n.counts.port + n.counts.gate + (n.counts.spoof ?? 0))}`;
    const what = n.mode === 'off' ? t('project.netOff') : t(n.mode === 'enforce' ? 'project.netRefused' : 'project.netCounted', { n: tries });
    if (!n.trial_until) return what;
    const until = new Date(n.trial_until), today = until.toDateString() === new Date().toDateString();
    // the words in brackets go to the next line together
    return `${what} (${t('project.netTrial', { time: today ? fmt.time(until) : fmt.dateTime(until, { day: 'numeric', month: 'short', hour: '2-digit', minute: '2-digit' }) }).replaceAll(' ', '\u00a0')})`;
  });
</script>

{#snippet actions()}
  <div class="pacts">
    {#if ws}
      {#if running}
        {#each ws.apps as a}<button class="primary" onclick={() => wm.open(`ws:${p.name}:${a.slug}`, `${p.name} · ${a.display_name}`, a.url, '🧩')}>{a.display_name}{a.health !== 'healthy' ? ` (${a.health})` : ''}</button>{/each}
        <button onclick={() => wm.open(`ws:${p.name}:terminal`, t('project.terminalTitle', { name: p.name }), terminalUrl(), '⌨️', { w: 900, h: 560 })}>{t('project.terminal')}</button>
        <button onclick={() => wm.openSys('files', { root: `ws:${p.name}` }, t('project.filesTitle', { name: p.name }))}>{t('sys.files')}</button>
        <button disabled={!!busy} onclick={() => run(t('project.stopping'), () => api.wsStop(p.name))}>{busy || t('project.stop')}</button>
      {:else if ws.status === 'stopped' || ws.status === 'failed'}
        <button class="primary" disabled={!!busy} onclick={() => run(t('project.starting'), () => api.wsStart(p.name))}>{busy || t('project.start')}</button>
      {:else}
        <span class="muted">{ws.status}…</span>
      {/if}
    {/if}
  </div>
{/snippet}

<!-- the rare actions: under the details of a row; in the project window — on the line of the main ones, to the right -->
{#snippet rare()}
  {#if ws}<a href={ws.url} target="_blank" rel="noopener"><button>Coder ↗</button></a>{/if}
  <button disabled={!!busy} onclick={() => editing ? editing = false : startEdit()}>{editing ? t('common.cancel') : t('project.edit')}</button>
  <span class="sp"></span>
  <button class="danger" disabled={!!busy} onclick={() => { if (confirm(t('project.confirmDelete', { name: p.name }))) run(t('project.deleting'), () => api.deleteProject(p.name)); }}>{t('common.delete')}</button>
{/snippet}

<!-- memory now: a meter and the figure next to it (`text` — how much to say: the row is short, the details are full) -->
{#snippet memory(text: string)}
  <span class="meter" role="img" aria-label="{memPct}%"><i style="width: {memPct}%"></i></span>
  <span class="pk">{text}{#if memLabel}{#if text}{' · '}{/if}<b>{memLabel}</b>{/if}</span>
{/snippet}

<article class="proj card stack" class:compact class:expanded={open || compact} class:off={!running} data-project={p.name}>
  {#if error}<div class="perr">{error}</div>{/if}
  {#if !compact}
    <div class="pmain">
      <div class="pid" role="button" tabindex="0" aria-expanded={open} title={p.spec.description ?? t('project.details')} onclick={toggle} onkeydown={onKey}>
        <AppIcon icon={{ sys: 'project' }} size={38} status={running ? 'ok' : 'off'} />
        <div class="ptxt">
          <div class="pname"><h3>{p.name}</h3><span class="badge st {statusClass(ws?.status)}">{ws?.status ?? t('project.noWorkspace')}</span></div>
          {#if p.spec.description}<div class="desc">{p.spec.description}</div>{:else}<div class="pengines">{p.spec.agents.join(', ')}</div>{/if}
          <!-- what the columns say, in one line: shown instead of them when the list is narrow. What asks for attention comes
               first — the end of the line is what gets cut -->
          <div class="pmeta" class:tight={mem?.state === 'tight'} class:stalled={mem?.state === 'stalled'}>
            {#if memLabel}<b>{memLabel}</b>{' · '}{/if}{#if p.agents?.waiting}<b class="wait">{t('project.waiting', { n: p.agents.waiting })}</b>{' · '}{/if}{mem ? memText : resources}{#if p.agents?.total}{' · '}{tn('project.sess', p.agents.total)}{/if}
          </div>
        </div>
      </div>
      <div class="pcell pres" class:tight={mem?.state === 'tight'} class:stalled={mem?.state === 'stalled'}>
        <span class="pv">{resources}</span>
        {#if mem}<span class="pmem">{@render memory(memUsed)}</span>{/if}
      </div>
      <div class="pcell pag">
        {#if p.agents?.total}
          <button class="link" title={t('project.openAgents')} onclick={() => wm.openSys('agents')}>{tn('project.sess', p.agents.total)}</button>
          {#if p.agents.waiting || p.agents.working}
            <span class="pk">{#if p.agents.waiting}<b class="wait">{t('project.waiting', { n: p.agents.waiting })}</b>{/if}{#if p.agents.waiting && p.agents.working}{' · '}{/if}{#if p.agents.working}{t('project.working', { n: p.agents.working })}{/if}</span>
          {/if}
        {:else if running}<span class="pk">{t('project.noSessions')}</span>{/if}
      </div>
      {@render actions()}
      <div class="ptools">
        <button class="pchev plain" aria-expanded={open} aria-label={t('project.details')} title={t('project.details')} onclick={toggle}><Glyph name="down" size={16} /></button>
        <!-- the project in a window of its own: one click from the row -->
        <button class="open" title={t('project.openWindow')} onclick={() => wm.openSys('project', { name: p.name }, p.name)}><Glyph name="external" size={14} /><span class="lbl">{p.name}</span></button>
      </div>
    </div>
  {/if}
  {#if open || compact}
    <div class="pmore">
      {#if compact}
        {#if p.spec.description}<div class="desc">{p.spec.description}</div>{/if}
        <div class="pbar">{@render actions()}<div class="pside">{@render rare()}</div></div>
        <!-- the project in four figures: what the rows of the list show in columns -->
        <div class="ptiles">
          <div class="ptile" class:tight={mem?.state === 'tight'} class:stalled={mem?.state === 'stalled'}>
            <span class="kicker">{t('project.fMemory')}</span>
            <b>{mem ? memText : size(p.spec.workspace.memory)}</b>
            {#if mem}<span class="pmem">{@render memory(memLabel ? '' : `${memPct} %`)}</span>{:else}<span class="pk">{t('project.tIdle')}</span>{/if}
          </div>
          <div class="ptile"><span class="kicker">{t('project.tCpu')}</span><b>{p.spec.workspace.cpu} CPU</b><span class="pk">{p.spec.workspace.runtime}</span></div>
          <div class="ptile"><span class="kicker">{t('project.tHome')}</span><b>{size(p.spec.workspace.home)}</b><span class="pk">/home</span></div>
          <div class="ptile">
            <span class="kicker">{t('sys.agents')}</span>
            {#if p.agents?.total}
              <button class="link" title={t('project.openAgents')} onclick={() => wm.openSys('agents')}>{tn('project.sess', p.agents.total)}</button>
              <span class="pk">{#if p.agents.waiting}<b class="wait">{t('project.waiting', { n: p.agents.waiting })}</b>{/if}{#if p.agents.waiting && p.agents.working}{' · '}{/if}{#if p.agents.working}{t('project.working', { n: p.agents.working })}{/if}{#if !p.agents.waiting && !p.agents.working}{p.spec.agents.join(', ')}{/if}</span>
            {:else}
              <b>{running ? t('project.noSessions') : '—'}</b><span class="pk">{p.spec.agents.join(', ')}</span>
            {/if}
          </div>
        </div>
      {/if}
      <div class="pcols">
        <section class="psec">
          <h4>{t('project.secWorkspace')}</h4>
          <dl class="facts">
            <dt>{t('project.fState')}</dt>
            <dd><span class="badge st {statusClass(ws?.status)}">{ws?.status ?? t('project.noWorkspace')}</span><span>{t('project.agent')}: {ws?.agent_status ?? '—'}</span></dd>
            {#if !compact}
              <dt>{t('project.fResources')}</dt>
              <dd>{resources} · {t('project.fHome', { size: size(p.spec.workspace.home) })}</dd>
              {#if mem}<dt>{t('project.fMemory')}</dt><dd class="pmem" class:tight={mem.state === 'tight'} class:stalled={mem.state === 'stalled'}>{@render memory(memText)}</dd>{/if}
              <dt>{t('project.fRuntime')}</dt>
              <dd>{p.spec.workspace.runtime}</dd>
            {/if}
            {#if showIps}
              <dt>{t('project.fNetwork')}</dt>
              <dd><code>{p.network}</code><span>{p.subnet}</span></dd>
              {#if ws?.ip}<dt>{t('project.fAddress')}</dt><dd><code>{ws.ip}</code></dd>{/if}
            {/if}
            <dt>Gate</dt>
            <dd><span class="badge st {p.gate.status === 'running' ? 'ok' : 'bad'}">{p.gate.status}</span><code>{p.gate.name}</code>{#if showIps && p.gate.detail}<span>{p.gate.detail}</span>{/if}</dd>
            {#if compact && netLine}<dt>{t('project.fNetRules')}</dt><dd>{netLine}</dd>{/if}
            <dt>{t('project.fEngines')}</dt>
            <dd>{p.spec.agents.join(', ') || '—'}</dd>
            {#if p.agents?.total && !compact}
              <dt>{t('sys.agents')}</dt>
              <dd><button class="link" onclick={() => wm.openSys('agents')}>{t('project.agentsLine', { total: p.agents.total, working: p.agents.working, waiting: p.agents.waiting })}</button></dd>
            {/if}
          </dl>
        </section>
        <section class="psec">
          <h4>{t('project.secAccess')} <span class="muted">capabilities</span></h4>
          <ul class="caps">
            {#each caps as c}
              {@const g = p.grants.find(g => g.capability === c)}
              {@const missing = p.missing_capabilities.includes(c)}
              <li class:on={!!g} class:warn={missing}>
                <label title={g ? `http://${c}.gate → ${g.app}` : missing ? t('project.noProvider') : t('project.grantHint')}>
                  <input type="checkbox" checked={!!g || missing} disabled={!!busy || missing}
                    onchange={(e) => { const on = (e.currentTarget as HTMLInputElement).checked; run(on ? t('project.granting') : t('project.revoking'), () => on ? api.grant(p.name, c) : api.revoke(p.name, c)); }} />
                  <span class="cname">{c}</span>
                </label>
                {#if g && (p.providers?.[c]?.length ?? 0) > 1}
                  <Dropdown value={g.app} ariaLabel={t('project.provider')} options={(p.providers?.[c] ?? []).map(a => ({ value: a, label: a }))} onchange={(v) => { if (v !== g.app) run(t('project.granting'), () => api.grant(p.name, c, v)); }} style="min-width: 9em" />
                {:else}
                  <span class="cto">{g ? `→ ${g.app}` : missing ? t('project.noProviderBadge') : t('project.notGranted')}</span>
                {/if}
              </li>
            {/each}
          </ul>
          {#if !caps.length}<div class="muted">{t('project.installProvider')}</div>{/if}
          {#if Object.keys(p.grant_env).length}
            <details class="env muted">
              <summary>{t('project.envIn')} ({tn('project.vars', Object.values(p.grant_env).flat().length)}, <code>/etc/cloudos/env.sh</code>)</summary>
              {#each Object.entries(p.grant_env) as [cap, keys]}<div><b>{cap}</b>: {keys.map(k => `$${k}`).join(', ')}</div>{/each}
            </details>
          {/if}
        </section>
      </div>
      {#if !compact}<div class="pfoot">{@render rare()}</div>{/if}
      {#if editing}
        <div class="pedit">
          <label class="fld full"><span>{t('project.description')}</span><textarea class="desc-edit" rows="3" placeholder={t('project.descriptionPlaceholder')} bind:value={edit.description}></textarea></label>
          <label class="fld"><span>CPU</span><input type="number" min="1" max="32" bind:value={edit.cpu} /></label>
          <label class="fld"><span>{t('project.fRam')}</span><input type="number" min="2" max="128" bind:value={edit.memory} /></label>
          <button class="primary" disabled={!!busy} onclick={() => run(t('project.applying'), async () => { await api.applyProject({ ...p.spec, description: edit.description.trim() || null, workspace: { ...p.spec.workspace, cpu: edit.cpu, memory: edit.memory } }); editing = false; })}>{busy || t('project.apply')}</button>
          <span class="muted full">{t('project.editHint')}</span>
        </div>
      {/if}
    </div>
  {/if}
</article>

<style>
  /* The list — the parent gives it the class .plist — is one grid, and every row takes its columns from it (subgrid): the
     cells line up from row to row, and the column of actions is as wide as the longest set of buttons in the list.
     who · resources · agents · actions · the two round buttons. Resources and agents are as wide as their longest text (a
     warning there is never cut while there is room), the first column takes the rest. The widths at which the list regroups
     are at the end of the file, in one place. */
  :global(.plist) {
    --pcols: minmax(210px, 1fr) minmax(132px, auto) minmax(112px, auto) auto auto;
    display: grid; grid-template-columns: var(--pcols); column-gap: calc(16px * var(--sp)); row-gap: calc(8px * var(--sp));
  }
  /* a heading of a group of rows (drawn by the parent) names the columns, so it stands on the same grid.
     a browser without subgrid drops the second declaration: every row is then a grid of its own, of the same columns */
  :global(.plist) > .proj, :global(.plist > .pgroup) { grid-column: 1 / -1; }
  :global(.plist) > .proj { display: grid; grid-template-columns: minmax(0, 1fr); grid-template-columns: subgrid; }
  .pmain, :global(.plist > .pgroup) { display: grid; grid-template-columns: var(--pcols); grid-template-columns: subgrid; column-gap: calc(16px * var(--sp)); }
  :global(.plist > .pgroup) { padding: 0 calc(14px * var(--sp) + 1px); align-items: end; }

  .proj { padding: 0; min-width: 0; }
  .proj.off h3 { opacity: .8; }
  .perr { grid-column: 1 / -1; color: var(--bad); font-size: .87rem; padding: calc(10px * var(--sp)) calc(14px * var(--sp)) 0; overflow-wrap: anywhere; }

  /* the row */
  .pmain { grid-column: 1 / -1; align-items: center; padding: calc(10px * var(--sp)) calc(14px * var(--sp)); }
  .pid { display: flex; align-items: center; gap: 12px; min-width: 0; border-radius: var(--r-sm); padding: 4px 6px; margin: -4px -6px; cursor: pointer; }
  .pid:hover { background: var(--fill); }
  .ptxt { display: flex; flex-direction: column; gap: 1px; min-width: 0; }
  .pname { display: flex; align-items: center; gap: 8px; min-width: 0; }
  h3 { margin: 0; font-size: 1.02rem; line-height: 1.3; min-width: 0; overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }
  .pname .badge { flex: none; }
  /* the owner's note: one line in the row (the whole text in the tooltip and in the project window) */
  .desc, .pengines { color: var(--muted); font-size: .86rem; line-height: 1.35; overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }
  .pmeta { display: none; color: var(--muted); font-size: .8rem; line-height: 1.35; font-variant-numeric: tabular-nums; overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }
  .pmeta b { font-weight: 600; }
  .pcell { display: flex; flex-direction: column; gap: 3px; min-width: 0; }
  .pv { font-size: .92rem; line-height: 1.3; font-variant-numeric: tabular-nums; white-space: nowrap; overflow: hidden; text-overflow: ellipsis; }
  .pk { font-size: .8rem; line-height: 1.35; color: var(--muted); font-variant-numeric: tabular-nums; white-space: nowrap; overflow: hidden; text-overflow: ellipsis; }
  .pk b { font-weight: 600; }
  .pmem { display: flex; align-items: center; gap: 8px; min-width: 0; }
  /* a fixed width: a meter that may shrink counts as its smallest size in the width of the column, and the figure next to it is cut */
  .meter { flex: none; width: 56px; height: 5px; border-radius: 3px; background: var(--fill-2); overflow: hidden; }
  /* a calm meter is neutral: colour is kept for the two states that ask for attention (the accent of a theme may be orange) */
  .meter i { display: block; height: 100%; border-radius: 3px; background: color-mix(in oklab, var(--ink) 46%, transparent); }
  .tight .meter i { background: var(--warn); } .tight .pk b, .pmeta.tight b { color: var(--warn); }
  .stalled .meter i { background: var(--bad); } .stalled .pk b, .pmeta.stalled b { color: var(--bad); }
  .link { background: none; border: 0; padding: 0; color: inherit; cursor: pointer; font: inherit; font-size: .92rem; line-height: 1.3; text-align: left; text-decoration: underline dotted; text-underline-offset: 3px; white-space: nowrap; align-self: flex-start; max-width: 100%; overflow: hidden; text-overflow: ellipsis; }
  .link:hover { text-decoration-style: solid; }
  .wait, .pmeta b.wait { color: var(--warn); }
  .pacts { display: flex; flex-wrap: wrap; gap: calc(6px * var(--sp)); align-items: center; justify-content: flex-end; min-width: 0; }
  .pacts :global(button) { white-space: nowrap; }
  .ptools { display: flex; align-items: center; gap: 2px; }
  .pchev, .open { display: grid; place-items: center; width: 30px; height: 30px; padding: 0; border-radius: 50%; background: none; border: 1px solid transparent; color: var(--muted); }
  @media (pointer: coarse) { .pchev, .open { width: 38px; height: 38px; } }
  .pchev:hover, .open:hover { background: var(--fill-2); color: var(--ink); border-color: var(--line); }
  .pchev :global(svg) { transition: transform var(--dur); }
  .proj.expanded .pchev :global(svg) { transform: rotate(180deg); }
  /* the text of the window button stays for screen readers */
  .open { position: relative; }
  .open .lbl { position: absolute; width: 1px; height: 1px; overflow: hidden; clip-path: inset(50%); white-space: nowrap; }

  /* the details: two columns of facts, then the rare actions */
  .pmore { grid-column: 1 / -1; display: flex; flex-direction: column; gap: calc(14px * var(--sp)); padding: calc(14px * var(--sp)) calc(16px * var(--sp)); border-top: 1px solid var(--card-line); min-width: 0; }
  .pcols { display: grid; grid-template-columns: minmax(0, 1fr) minmax(0, 1fr); gap: calc(14px * var(--sp)) calc(28px * var(--sp)); }
  .psec { min-width: 0; }
  h4 { margin: 0 0 calc(8px * var(--sp)); font-size: .74rem; font-weight: 600; letter-spacing: .06em; text-transform: uppercase; color: var(--muted); }
  h4 .muted { font-size: inherit; font-weight: 400; letter-spacing: 0; text-transform: none; opacity: .8; margin-left: 4px; }
  .facts { display: grid; grid-template-columns: max-content minmax(0, 1fr); gap: calc(7px * var(--sp)) calc(16px * var(--sp)); margin: 0; font-size: .9rem; align-items: baseline; }
  .facts dt { color: var(--muted); }
  .facts dd { margin: 0; min-width: 0; display: flex; flex-wrap: wrap; align-items: center; gap: 4px 8px; overflow-wrap: anywhere; }
  .facts dd.pmem .meter { width: 120px; }
  .facts dd.pmem .pk { font-size: inherit; color: inherit; white-space: normal; overflow: visible; }
  .caps { list-style: none; margin: 0; padding: 0; }
  .caps li { display: grid; grid-template-columns: minmax(0, 1fr) auto; align-items: center; column-gap: 12px; min-height: calc(36px * var(--sp)); border-bottom: 1px solid var(--card-line); }
  .caps li:last-child { border-bottom: 0; }
  .caps label { display: flex; align-items: center; gap: 9px; min-width: 0; cursor: pointer; }
  .cname { font-family: ui-monospace, "JetBrains Mono", Menlo, Consolas, monospace; font-size: .88rem; overflow-wrap: anywhere; }
  .cto { color: var(--muted); font-size: .86rem; white-space: nowrap; }
  .caps li.on .cto { color: var(--ok); } .caps li.warn .cto { color: var(--warn); }
  .env { margin-top: calc(8px * var(--sp)); overflow-wrap: anywhere; }
  .pfoot { display: flex; flex-wrap: wrap; align-items: center; gap: calc(8px * var(--sp)); }
  .pfoot a, .pside a { display: contents; }
  .pfoot .sp { flex: 1; }
  .pedit { display: grid; grid-template-columns: 8em 9em auto minmax(0, 1fr); align-items: end; gap: calc(10px * var(--sp)); padding-top: calc(12px * var(--sp)); border-top: 1px solid var(--card-line); }
  .fld { display: flex; flex-direction: column; gap: 4px; min-width: 0; }
  .fld > span { font-size: .78rem; color: var(--muted); }
  .fld input, .fld textarea { width: 100%; box-sizing: border-box; }
  .full { grid-column: 1 / -1; }
  .desc-edit { display: block; resize: vertical; }

  /* the window of one project: no row, no frame — the details are the page. The note, the actions (everyday ones on the
     left, the rare ones on the right), four figures, then the two columns of facts */
  .proj.compact { background: transparent; border: 0; box-shadow: none; backdrop-filter: none; -webkit-backdrop-filter: none; }
  .proj.compact .pmore { padding: 0; border-top: 0; gap: calc(16px * var(--sp)); }
  .proj.compact .desc { white-space: pre-wrap; overflow-wrap: anywhere; overflow: visible; font-size: .95rem; line-height: 1.45; color: inherit; }
  .pbar { display: flex; flex-wrap: wrap; align-items: center; gap: calc(8px * var(--sp)) calc(16px * var(--sp)); }
  .pbar .pacts { justify-content: flex-start; }
  .pside { display: flex; flex-wrap: wrap; align-items: center; gap: calc(6px * var(--sp)); margin-left: auto; }
  .pside .sp { display: none; }
  .ptiles { display: grid; grid-template-columns: repeat(4, minmax(0, 1fr)); gap: calc(10px * var(--sp)); }
  .ptile { display: flex; flex-direction: column; gap: 4px; min-width: 0; padding: calc(11px * var(--sp)) calc(13px * var(--sp)); background: var(--fill); border-radius: var(--r-sm); }
  .ptile > b, .ptile > .link { font-size: 1.12rem; line-height: 1.25; font-weight: 600; font-variant-numeric: tabular-nums; white-space: nowrap; overflow: hidden; text-overflow: ellipsis; }
  .ptile .pmem .meter { flex: 1 1 auto; width: auto; min-width: 40px; }
  .ptile .pmem .pk { flex: none; }
  .proj.compact .pcols { padding-top: calc(4px * var(--sp)); }

  /* The list narrows. First the buttons leave the row for a line of their own, under the text of the first column. */
  @container (max-width: 1060px) {
    :global(.plist) { --pcols: minmax(210px, 1fr) minmax(132px, auto) minmax(112px, auto) auto; }
    .pmain { row-gap: calc(10px * var(--sp)); }
    .pmain > .pacts { grid-column: 1 / -1; grid-row: 2; justify-content: flex-start; padding-left: 50px; }
  }
  /* Then the columns of resources and agents fold into one line under the name, and the details stack. */
  @container (max-width: 640px) {
    :global(.plist) { --pcols: minmax(0, 1fr) auto; column-gap: calc(8px * var(--sp)); }
    .pmain { column-gap: calc(8px * var(--sp)); }
    .pres, .pag, :global(.plist > .pgroup > .gl) { display: none; }
    .pmeta { display: block; }
    .pmain > .pacts { padding-left: 0; }
    .pmain > .pacts > :global(button) { flex: 1 1 auto; padding-inline: calc(10px * var(--sp)); }
    .pcols { grid-template-columns: minmax(0, 1fr); }
    .ptiles { grid-template-columns: repeat(2, minmax(0, 1fr)); }
    .pside { margin-left: 0; }
    .pedit { grid-template-columns: minmax(0, 1fr) minmax(0, 1fr); }
    .pedit > button { grid-column: 1 / -1; }
  }
</style>
