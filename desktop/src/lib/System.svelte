<script lang="ts">
  // The "System" window, top to bottom: the host at a glance, the services of the core, the owner's servers, the memory
  // guard, what the agents have spent, the feed of events. Every section is a heading and one card.
  import { api, ApiError, type SystemStatus, type Event, type UsageSummary, type HostView, type PressureConfig, type ExposureFinding } from './api';
  import { wm } from './windows.svelte';
  import { t, fmt } from './i18n.svelte';
  import { toast } from './toast.svelte';
  import HostMonitor from './HostMonitor.svelte';
  import Glyph from './Glyph.svelte';
  let status = $state<SystemStatus | null>(null);
  let events = $state<Event[]>([]);
  let usage = $state<UsageSummary | null>(null);
  let error = $state('');
  // owner's servers: the list, the busy row action, the "add" form and the install command shown after creation or a re-issued code
  let hosts = $state<HostView[]>([]);
  let hostBusy = $state('');
  let hostName = $state('');
  let hostNote = $state('');
  let install = $state<{ name: string; cmd: string } | null>(null);
  let uninstall = $state<{ name: string; cmd: string } | null>(null);
  const loadHosts = () => api.hosts().then(h => hosts = h).catch(() => {});
  // memory guard: the stand-wide rule and the projects where processes are never ended
  let pc = $state<PressureConfig | null>(null);
  let pcProjects = $state<string[]>([]);
  $effect(() => { api.pressure().then(p => pc = p).catch(() => {}); api.projects().then(p => pcProjects = p.map(x => x.name)).catch(() => {}); });
  async function savePc(patch: Record<string, unknown>) {
    try { pc = await api.pressurePut(patch); } catch (e) { toast.push({ kind: 'error', title: t('system.memTitle'), text: e instanceof Error ? e.message : String(e) }); api.pressure().then(p => pc = p).catch(() => {}); }
  }
  const numOf = (e: Event_, lo: number, hi: number) => Math.min(hi, Math.max(lo, Number((e.currentTarget as HTMLInputElement).value) || lo));
  type Event_ = { currentTarget: EventTarget | null };
  // what is open on the host: danger and warn findings, danger first; asked when the window opens and again only when the counts in
  // the status change. A core without the report answers 404 — then nothing is shown; another failure keeps what was shown
  let exposure = $state<ExposureFinding[]>([]);
  let exposureSeen: string | null = null;
  const RANK: Record<string, number> = { danger: 0, warn: 1 };
  function loadExposure(s: SystemStatus) {
    const k = JSON.stringify(s.exposure ?? null);
    if (k === exposureSeen) return;
    exposureSeen = k;
    api.exposure()
      .then(x => { exposure = (Array.isArray(x?.findings) ? x.findings : []).filter(f => f && f.level !== 'info').sort((a, b) => (RANK[a.level] ?? 0) - (RANK[b.level] ?? 0)); })
      .catch(e => { if (e instanceof ApiError && e.status === 404) exposure = []; else exposureSeen = null; });
  }
  async function load() { try { [status, events] = await Promise.all([api.status(), api.events()]); error = ''; loadExposure(status); api.usageSummary(30).then(u => usage = u).catch(() => {}); loadHosts(); } catch (e) { error = e instanceof Error ? e.message : String(e); } }
  $effect(() => { load(); const t = setInterval(load, 10000); return () => clearInterval(t); });
  const fmtK = (n: number) => n >= 1_000_000 ? (n / 1_000_000).toFixed(1) + 'M' : n >= 1000 ? (n / 1000).toFixed(1) + 'k' : String(n);
  /** A server action: `key` marks the busy row, an error goes to a toast, the list is reloaded afterwards. */
  async function hostAct(key: string, f: () => Promise<unknown>) {
    hostBusy = key;
    try { await f(); } catch (e) { toast.push({ kind: 'error', title: t('system.hosts'), text: e instanceof Error ? e.message : String(e) }); }
    finally { hostBusy = ''; loadHosts(); }
  }
  const put = (v: HostView) => { hosts = hosts.map(h => h.name === v.name ? v : h); };
  const probe = (h: HostView) => hostAct(`${h.name}:probe`, async () => put(await api.hostProbe(h.name)));
  const code = (h: HostView) => hostAct(`${h.name}:code`, async () => { const v = await api.hostCode(h.name); install = { name: v.name, cmd: v.install ?? '' }; });
  const remove = (h: HostView) => { if (!window.confirm(t('system.hostsRemoveConfirm', { name: h.name }))) return; hostAct(`${h.name}:remove`, async () => { await api.hostRemove(h.name); if (install?.name === h.name) install = null; uninstall = { name: h.name, cmd: h.uninstall }; toast.push({ kind: 'ok', title: t('system.hostsRemoved', { name: h.name }) }); }); };
  // the switch: off — the core stops agentd on the server and leaves it alone; on — probes again (agentd must be started there)
  const toggle = (h: HostView) => hostAct(`${h.name}:toggle`, async () => { const v = await api.hostEdit(h.name, { enabled: !!h.disabled }); put(v); toast.push(v.disabled ? { kind: 'ok', title: t('system.hostsSwitchedOff', { name: h.name }) } : v.status === 'online' ? { kind: 'ok', title: t('system.hostsSwitchedOn', { name: h.name }) } : { kind: 'error', title: t('system.hostsSwitchedOnOffline', { name: h.name }) }); });
  // the core pushes its embedded agentd, the server restarts it: the fingerprint is re-read by a probe a few seconds later; track() already shows the error toast
  const update = (h: HostView) => hostAct(`${h.name}:update`, () => toast.track(t('system.hostsUpdating', { name: h.name }), () => api.hostUpdate(h.name), () => { setTimeout(() => probe(h), 5000); return { text: t('system.hostsUpdated') }; }).catch(() => {}));
  const add = () => { const name = hostName.trim(); if (name) hostAct('add', async () => { const v = await api.hostAdd(name, hostNote.trim()); install = { name: v.name, cmd: v.install ?? '' }; hostName = ''; hostNote = ''; }); };
  async function copyText(text: string) { try { await navigator.clipboard.writeText(text); toast.push({ kind: 'ok', title: t('system.hostsCopied') }); } catch { toast.push({ kind: 'error', title: t('system.hostsCopyFailed') }); } }
  const copy = () => { if (install) copyText(install.cmd); };
  const behind = (h: HostView) => h.status === 'online' && !!h.agentd_version && h.agentd_version !== h.core_agentd_version;
  const seen = (iso: string) => { const a = fmt.ago(iso); return a === t('time.now') ? a : t('system.hostsLastSeen', { ago: a }); };
  const facts = (h: HostView) => [
    h.user ? { text: h.hostname ? `${h.user}@${h.hostname}` : h.user } : null,
    h.os || h.arch ? { text: [h.os, h.arch].filter(Boolean).join(' ') } : null,
    h.agentd_version ? { text: t('system.hostsAgentd', { version: h.agentd_version.slice(0, 8) }), title: h.agentd_version } : null,
    { text: h.llm ? t('system.hostsLlm', { provider: h.llm }) : t('system.hostsLlmNone') },
    h.status === 'offline' && h.last_seen ? { text: seen(h.last_seen) } : null,
  ].filter((f): f is { text: string; title?: string } => !!f);
  const exempt = (name: string) => pc?.projects?.[name]?.action === 'notify';
  // the feed: the day is said once, at the first event of it
  const day = (iso: string) => iso.slice(0, 10);
</script>

<div class="system">
  <div class="stop">
    <div class="sver">
      {#if status}
        <b>AgentVerse OS {status.version}</b>{#if status.build && status.build !== 'dev'}<span class="muted">{t('settings.sys.build', { build: status.build })}</span>{/if}
        {#if status.update_available}<span class="badge ok">{t('settings.sys.updateAvailable')}</span>{/if}
      {/if}
    </div>
    <div class="row">
      <button onclick={() => wm.openSys('updates')}><Glyph name="update" size={15} /> {t('sys.updates')}</button>
      <button onclick={() => wm.openSys('setup')}><Glyph name="rocket" size={15} /> {t('sys.setup')}</button>
    </div>
  </div>
  {#if error}<div class="card serr">{error}</div>{/if}

  <section class="sect">
    <div class="sh"><h2>{t('system.monitor')}</h2></div>
    <div class="card"><HostMonitor page /></div>
  </section>

  {#if status}
    <section class="sect">
      <div class="sh"><h2>{t('system.services')}</h2></div>
      <div class="card comps">
        {#each status.components as c (c.name)}
          <div class="comp"><span class="badge st {c.status === 'ok' ? 'ok' : 'bad'}">{c.status}</span><b>{c.name}</b><span class="cd">{c.detail}</span></div>
        {/each}
      </div>
    </section>
  {/if}

  {#if exposure.length}
    <section class="sect expo">
      <div class="sh"><h2>{t('hostAccess.exposure')}</h2></div>
      <div class="card xlist">
        {#each exposure as f, i (`${f.code}|${f.subject}|${f.detail ?? ''}|${i}`)}
          {@const lvl = f.level === 'warn' ? 'warn' : 'danger'}
          <div class="xrow" data-code={f.code} data-level={lvl}>
            <span class="lvl {lvl}" role="img" aria-label={lvl === 'warn' ? t('hostAccess.badge.warn') : t('hostAccess.badge.danger')}></span>
            <div class="xb"><div class="xt">{f.text}</div><div class="xs"><code>{f.subject}</code>{#if f.detail}{' '}<code>{f.detail}</code>{/if}</div></div>
          </div>
        {/each}
      </div>
    </section>
  {/if}

  <section class="sect">
    <div class="sh"><h2>{t('system.hosts')}</h2></div>
    <div class="card hosts">
      <p class="hint">{t('system.hostsHint')}</p>
      {#each hosts as h (h.name)}
        <div class="host" class:off={h.disabled}>
          <button class="switch host-switch" class:on={!h.disabled} aria-pressed={!h.disabled} aria-label={t('system.hostsSwitch')} title={h.disabled ? t('system.hostsSwitchOnHint') : t('system.hostsSwitchOffHint')} disabled={!!hostBusy || !h.addr} onclick={() => toggle(h)}></button>
          <div class="hwho">
            <div class="hname">
              <b>{h.name}</b>
              {#if h.disabled}<span class="badge st">{t('system.hostsDisabled')}</span>{:else if h.status === 'online'}<span class="badge st ok">{t('system.hostsOnline')}</span>{:else if h.status === 'offline'}<span class="badge st bad">{t('system.hostsOffline')}</span>{:else}<span class="badge st warn">{t('system.hostsWaiting')}</span>{/if}
              {#if behind(h)}<span class="badge warn">{t('system.hostsBehind')}</span>{/if}
            </div>
            {#if h.note}<div class="hnote">{h.note}</div>{/if}
            {#if h.addr}
              <!-- the facts as one line of text: a separator stays with the word before it, so a wrapped line never starts with one -->
              <div class="hfacts"><code>{h.addr}:{h.port}</code>{#each facts(h) as f}{'\u00A0· '}<span title={f.title}>{f.text}</span>{/each}</div>
              {#if h.status === 'offline' && h.last_error}<div class="herr">{h.last_error}</div>{/if}
            {/if}
          </div>
          <div class="hacts">
            {#if behind(h)}<button class="primary" disabled={!!hostBusy} onclick={() => update(h)}>{t('system.hostsUpdateAgentd')}</button>{/if}
            <button disabled={!!hostBusy || !h.addr || h.disabled} onclick={() => probe(h)}>{hostBusy === `${h.name}:probe` ? t('system.hostsProbing') : t('system.hostsProbe')}</button>
            <button disabled={!!hostBusy} onclick={() => code(h)}>{t('system.hostsCode')}</button>
            <button class="danger" disabled={!!hostBusy} onclick={() => remove(h)}>{t('system.hostsRemove')}</button>
          </div>
        </div>
      {:else}
        <div class="muted hempty">{t('system.hostsEmpty')}</div>
      {/each}
      {#if install}
        <div class="install">
          <b>{t('system.hostsInstallTitle', { name: install.name })}</b>
          <div class="icmd"><code class="cmd">{install.cmd}</code><button onclick={copy}>{t('system.hostsCopy')}</button></div>
          <div class="muted">{t('system.hostsInstallHint')}</div>
        </div>
      {/if}
      {#if uninstall}
        <div class="install">
          <b>{t('system.hostsUninstallTitle', { name: uninstall.name })}</b>
          <div class="icmd"><code class="cmd">{uninstall.cmd}</code><button onclick={() => copyText(uninstall!.cmd)}>{t('system.hostsCopy')}</button></div>
          <div class="muted">{t('system.hostsUninstallHint')}</div>
        </div>
      {/if}
      <div class="hadd">
        <span class="kicker">{t('system.hostsAdd')}</span>
        <input class="hn" placeholder={t('system.hostsName')} aria-label={t('system.hostsName')} bind:value={hostName} maxlength={40} autocapitalize="off" spellcheck="false" onkeydown={(e) => { if (e.key === 'Enter') add(); }} />
        <input class="ht" placeholder={t('system.hostsNote')} aria-label={t('system.hostsNote')} bind:value={hostNote} maxlength={500} onkeydown={(e) => { if (e.key === 'Enter') add(); }} />
        <button class="primary" disabled={!!hostBusy || !hostName.trim()} onclick={add}>{hostBusy === 'add' ? t('system.hostsAdding') : t('system.hostsAddBtn')}</button>
      </div>
    </div>
  </section>

  {#if pc}
    <section class="sect">
      <div class="sh"><h2>{t('system.memTitle')}</h2></div>
      <div class="card">
        <div class="srow">
          <div class="sl"><b>{t('system.memWatch')}</b><span>{t('system.memHint')}</span></div>
          <div class="sc"><button class="switch host-switch" class:on={pc.enabled} role="switch" aria-checked={pc.enabled} aria-label={t('system.memWatch')} onclick={() => savePc({ enabled: !pc!.enabled })}></button></div>
        </div>
        <div class="srow" class:off={!pc.enabled}>
          <div class="sl"><b>{t('system.memOnStall')}</b></div>
          <div class="sc">
            <span class="segc">
              <button class="sg" class:on={pc.action === 'kill'} disabled={!pc.enabled} onclick={() => savePc({ action: 'kill' })}>{t('system.memKill')}</button>
              <button class="sg" class:on={pc.action === 'notify'} disabled={!pc.enabled} onclick={() => savePc({ action: 'notify' })}>{t('system.memNotify')}</button>
            </span>
          </div>
        </div>
        <div class="srow" class:off={!pc.enabled}>
          <div class="sl"><b>{t('system.memStall')}</b><span>{t('system.memStallHint')}</span></div>
          <div class="sc num">
            <span>{t('system.memFrom')}</span>
            <input type="number" min="20" max="100" step="5" value={pc.full_pct} disabled={!pc.enabled} aria-label={t('system.memThreshold')} onchange={(e) => savePc({ full_pct: numOf(e, 20, 100) })} /><span>%</span>
            <span>{t('system.memLonger')}</span>
            <input type="number" min="0.5" max="60" step="0.5" value={Math.round(pc.hold_secs / 6) / 10} disabled={!pc.enabled} aria-label={t('system.memLonger')} onchange={(e) => savePc({ hold_secs: Math.round(numOf(e, 0.5, 60) * 60) })} /><span>{t('system.memMin')}</span>
          </div>
        </div>
        {#if pcProjects.length}
          <div class="srow wide" class:off={!pc.enabled || pc.action !== 'kill'}>
            <div class="sl"><b>{t('system.memExempt')}</b><span>{t('system.memExemptHint')}</span></div>
            <div class="sc chips">
              {#each pcProjects as name (name)}
                <label class="chip" class:on={exempt(name)}><input type="checkbox" checked={exempt(name)} disabled={!pc.enabled || pc.action !== 'kill'} onchange={(e) => savePc({ projects: { [name]: (e.currentTarget as HTMLInputElement).checked ? { ...(pc!.projects?.[name] ?? {}), action: 'notify' } : null } })} /><span>{name}</span></label>
              {/each}
            </div>
          </div>
        {/if}
        <div class="srow">
          <div class="sl"><b>{t('system.memLong')}</b><span>{t('system.memLongHint')}</span></div>
          <div class="sc num">
            <input type="number" min="0" max="168" step="0.25" value={pc.long_turn_hours} aria-label={t('system.memLongTurn')} onchange={(e) => { const v = numOf(e, 0, 168); savePc({ long_turn_hours: v > 0 && v < 0.25 ? 0.25 : v }); }} /><span>{t('system.memH')}</span>
          </div>
        </div>
      </div>
    </section>
  {/if}

  <section class="sect">
    <div class="sh">
      <h2>{t('system.usage')}</h2>
      {#if usage && usage.total.turns}<span class="utotal"><b>${usage.total.cost_usd.toFixed(2)}</b><span class="muted">{t('system.usage30')} · {fmtK(usage.total.input)}↑ {fmtK(usage.total.output)}↓ · cache {fmtK(usage.total.cache_read)} · {t('system.usageTurns', { n: usage.total.turns })}</span></span>{/if}
    </div>
    <div class="card">
      {#if usage && usage.total.turns}
        <div class="utabs">
          <div class="tscroll"><table class="usage"><thead><tr><th>{t('system.usageProject')}</th><th>$</th><th>↑</th><th>↓</th></tr></thead><tbody>{#each usage.by_project as b}<tr><td>{b.key}</td><td>{b.cost_usd.toFixed(2)}</td><td>{fmtK(b.input + b.cache_read + b.cache_create)}</td><td>{fmtK(b.output)}</td></tr>{/each}</tbody></table></div>
          <div class="tscroll"><table class="usage"><thead><tr><th>{t('system.usageModel')}</th><th>$</th><th>{t('system.usageTurnsShort')}</th></tr></thead><tbody>{#each usage.by_model as b}<tr><td>{b.key}</td><td>{b.cost_usd.toFixed(2)}</td><td>{b.turns}</td></tr>{/each}</tbody></table></div>
          <div class="tscroll"><table class="usage"><thead><tr><th>{t('system.usageDay')}</th><th>$</th></tr></thead><tbody>{#each usage.by_day.slice(-7) as b}<tr><td>{b.key}</td><td>{b.cost_usd.toFixed(2)}</td></tr>{/each}</tbody></table></div>
        </div>
      {:else}<span class="muted">{t('system.usageEmpty')}</span>{/if}
    </div>
  </section>

  <section class="sect">
    <div class="sh"><h2>{t('system.events')}</h2></div>
    <div class="card feed">
      {#each events as e, i}
        {#if i === 0 || day(e.at) !== day(events[i - 1].at)}<div class="fday kicker">{fmt.date(e.at, { day: 'numeric', month: 'long' })}</div>{/if}
        <div class="ev"><time datetime={e.at}>{e.at.slice(11, 19)}</time><span class="ek">{e.kind}</span><span class="es">{e.subject}</span><span class="em">{e.message}</span></div>
      {/each}
      {#if !events.length}<div class="muted">{t('common.empty')}</div>{/if}
    </div>
  </section>
</div>

<style>
  .system { display: flex; flex-direction: column; gap: calc(20px * var(--sp)); }
  .stop { display: flex; align-items: center; justify-content: space-between; gap: 8px 14px; flex-wrap: wrap; min-height: 34px; }
  .sver { display: flex; align-items: baseline; flex-wrap: wrap; gap: 4px 10px; min-width: 0; }
  .stop button { display: inline-flex; align-items: center; gap: 7px; white-space: nowrap; }
  .serr { border-color: var(--bad); overflow-wrap: anywhere; }

  /* services of the core: a state, a name, what it says about itself — as many in a line as fit */
  .comps { display: grid; grid-template-columns: repeat(auto-fill, minmax(min(150px, 100%), 1fr)); gap: calc(10px * var(--sp)) calc(20px * var(--sp)); }
  .comp { display: grid; grid-template-columns: auto minmax(0, 1fr); align-items: center; column-gap: 8px; row-gap: 1px; min-width: 0; }
  .comp .badge { grid-row: 1 / span 2; align-self: center; }
  .comp b { font-weight: 600; min-width: 0; overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }
  .cd { grid-column: 2; color: var(--muted); font-size: .82rem; min-width: 0; overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }

  /* what is open on the server: a level mark · the core's sentence · what and where, in mono (foreign text wraps) */
  .xlist { display: flex; flex-direction: column; gap: calc(8px * var(--sp)); }
  .xrow { display: flex; gap: 10px; align-items: baseline; min-width: 0; }
  .xb { min-width: 0; flex: 1; display: flex; flex-direction: column; gap: 2px; }
  .xt { line-height: 1.4; overflow-wrap: anywhere; }
  .xs { display: flex; flex-wrap: wrap; gap: 4px; font-size: .84rem; min-width: 0; }
  .xs code { word-break: break-all; }
  .lvl { flex: none; width: 8px; height: 8px; border-radius: 50%; background: currentColor; transform: translateY(-1px); }
  .lvl.danger { color: var(--bad); } .lvl.warn { color: var(--warn); }

  /* owner's servers: the switch · who · where and what runs there · actions */
  .hosts { display: flex; flex-direction: column; }
  .hint { margin: 0 0 calc(4px * var(--sp)); color: var(--muted); font-size: .87rem; line-height: 1.4; }
  .host { display: grid; grid-template-columns: auto minmax(0, 1fr) auto; align-items: center; gap: 8px calc(16px * var(--sp)); padding: calc(12px * var(--sp)) 0; border-top: 1px solid var(--card-line); }
  .host.off .hwho { opacity: .6; }
  /* the switch stands at the line of the name, whatever the height of the text next to it */
  .host > .host-switch { align-self: start; margin-top: 2px; }
  .hwho { min-width: 0; display: flex; flex-direction: column; gap: 4px; }
  .hname { display: flex; align-items: center; flex-wrap: wrap; gap: 4px 8px; }
  .hname b { font-size: 1.02rem; overflow-wrap: anywhere; }
  .hnote { font-size: .9rem; line-height: 1.35; overflow-wrap: anywhere; }
  .hfacts { color: var(--muted); font-size: .84rem; line-height: 1.6; overflow-wrap: anywhere; }
  .herr { color: var(--bad); font-size: .84rem; overflow-wrap: anywhere; }
  .hacts { display: flex; flex-wrap: wrap; align-items: center; justify-content: flex-end; gap: calc(6px * var(--sp)); }
  .hacts button { white-space: nowrap; }
  .hempty { padding: calc(10px * var(--sp)) 0; border-top: 1px solid var(--card-line); }
  .install { display: flex; flex-direction: column; gap: 8px; margin: calc(4px * var(--sp)) 0 calc(12px * var(--sp)); padding: calc(12px * var(--sp)) calc(14px * var(--sp)); border: 1px solid var(--accent-line); border-radius: var(--r-sm); background: var(--accent-soft); }
  .icmd { display: flex; align-items: flex-start; gap: 8px; }
  .cmd { flex: 1; min-width: 0; padding: 7px 10px; background: var(--panel-2); border-radius: var(--r-sm); white-space: pre-wrap; word-break: break-all; user-select: all; }
  .hadd { display: grid; grid-template-columns: auto minmax(160px, 1fr) minmax(200px, 2fr) auto; align-items: center; gap: calc(8px * var(--sp)) calc(10px * var(--sp)); padding-top: calc(12px * var(--sp)); border-top: 1px solid var(--card-line); }
  .hadd input { min-width: 0; width: 100%; box-sizing: border-box; }

  /* the memory guard: figures in a sentence, projects as chips */
  .num { color: var(--muted); font-size: .9rem; }
  .num input { width: 5.2em; }
  .chips { gap: calc(6px * var(--sp)); }
  .chip { display: inline-flex; align-items: center; gap: 7px; padding: calc(3px * var(--sp)) 11px calc(3px * var(--sp)) 9px; border: 1px solid var(--card-line); border-radius: 999px; background: var(--fill); font-size: .88rem; cursor: pointer; }
  .chip.on { border-color: color-mix(in oklab, var(--warn) 55%, transparent); color: var(--warn); }

  /* what the agents have spent: three tables on one grid, figures to the right */
  .utotal { display: flex; align-items: baseline; flex-wrap: wrap; gap: 2px 10px; min-width: 0; }
  .utotal b { font-size: 1.25rem; font-variant-numeric: tabular-nums; }
  .utabs { display: grid; grid-template-columns: minmax(0, 1.5fr) minmax(0, 1.4fr) minmax(0, 1fr); gap: calc(14px * var(--sp)) calc(28px * var(--sp)); align-items: start; }
  table.usage { width: 100%; border-collapse: collapse; font-size: .86rem; font-variant-numeric: tabular-nums; }
  table.usage th, table.usage td { padding: 4px 0 4px 14px; text-align: right; white-space: nowrap; }
  table.usage th:first-child, table.usage td:first-child { padding-left: 0; text-align: left; white-space: normal; overflow-wrap: anywhere; }
  table.usage th { color: var(--muted); font-size: .74rem; font-weight: 600; letter-spacing: .06em; text-transform: uppercase; border-bottom: 1px solid var(--card-line); }
  table.usage tbody tr + tr td { border-top: 1px solid color-mix(in oklab, var(--card-line) 55%, transparent); }

  /* the feed: time · what kind · about what · the message, in columns */
  .feed { display: grid; grid-template-columns: auto auto auto minmax(0, 1fr); align-items: baseline; gap: calc(5px * var(--sp)) calc(14px * var(--sp)); font-size: .87rem; }
  .ev { display: contents; }
  .fday { grid-column: 1 / -1; margin-top: calc(8px * var(--sp)); }
  .fday:first-child { margin-top: 0; }
  .ev time { font-family: ui-monospace, "JetBrains Mono", Menlo, Consolas, monospace; font-size: .8rem; color: var(--muted); }
  .ek { color: var(--muted); }
  .es { font-weight: 600; overflow-wrap: anywhere; }
  .em { min-width: 0; overflow-wrap: anywhere; }
  .feed > .muted { grid-column: 1 / -1; }

  @container win (max-width: 880px) {
    .host { grid-template-columns: auto minmax(0, 1fr); }
    .hacts { grid-column: 2; justify-content: flex-start; }
    .utabs { grid-template-columns: minmax(0, 1fr); }
  }
  @container win (max-width: 620px) {
    .hadd { grid-template-columns: minmax(0, 1fr); }
    .feed { grid-template-columns: auto auto minmax(0, 1fr); }
    .em { grid-column: 1 / -1; padding-bottom: calc(5px * var(--sp)); }
  }
</style>
