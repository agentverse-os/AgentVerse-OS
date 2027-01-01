<script lang="ts">
  // The host at a glance: processor, memory, storage, who holds the memory. One component draws the "System monitor"
  // widget and, wider (`page`), the top of the System window — the same figures in both places.
  import { api, type MonitorSnapshot } from './api';
  import { spark } from './widgets/util';
  import { wm } from './windows.svelte';
  import { t, tn, fmt } from './i18n.svelte';
  import Glyph from './Glyph.svelte';
  let { page = false }: { page?: boolean } = $props();
  let m = $state<MonitorSnapshot | null>(null);
  let error = $state('');
  async function load() { try { m = await api.monitor(); error = ''; } catch (e) { error = e instanceof Error ? e.message : String(e); } }
  $effect(() => { load(); const id = setInterval(load, 5000); return () => clearInterval(id); });
  const memPct = $derived(m && m.host.mem_total ? Math.round(m.host.mem_used / m.host.mem_total * 100) : 0);
  function uptime(s: number) { const d = Math.floor(s / 86400), h = Math.floor(s % 86400 / 3600), mi = Math.floor(s % 3600 / 60); return d ? t('widgets.monitor.uptimeDH', { d, h }) : t('widgets.monitor.uptimeHM', { h, m: mi }); }
  // "9.9 of 20.6 GB": the unit is said once when both sizes are in the same one
  const of = (a: number, b: number) => { const [x, ux] = fmt.bytes(a).split(' '), y = fmt.bytes(b); return t('widgets.monitor.of', { a: ux === y.split(' ')[1] ? x : `${x} ${ux}`, b: y }); };

  // Storage as volumes: a plain file system, or a ZFS pool with what its datasets hold. Mount points of one pool all
  // report the same free space, so they are never listed one by one.
  type Vol = { key: string; name: string; mount?: string; used: number; total: number; free: number; pct: number; limit?: number; critical?: number; state: '' | 'warn' | 'bad'; health?: string; parts: { name: string; used: number }[] };
  const vols = $derived.by(() => {
    if (!m) return [] as Vol[];
    const out: Vol[] = [];
    const zfs = m.disks.filter(d => d.fs === 'zfs'), plain = m.disks.filter(d => d.fs !== 'zfs');
    const seen = new Set<string>();
    for (const d of plain) {
      const k = `${d.total}:${d.avail}`; if (seen.has(k)) continue; seen.add(k);   // the same size and free space — the same file system
      const pct = d.total ? Math.round((d.total - d.avail) / d.total * 100) : 0;
      out.push({ key: d.mount, name: d.mount === '/' ? t('widgets.monitor.rootDisk') : d.mount, mount: d.mount === '/' ? '/' : undefined, used: d.total - d.avail, total: d.total, free: d.avail, pct, state: pct >= 95 ? 'bad' : pct >= 85 ? 'warn' : '', parts: [] });
    }
    // from `limit` scheduled snapshots stop growing in number, from `critical` no new ones are taken (backup.rs)
    const limit = m.pool_full_pct || 85, critical = m.pool_critical_pct || 95;
    if (m.pools?.length) {
      for (const p of m.pools) {
        // what can still be written is what the datasets report: the pool keeps a reserve of its own
        const free = m.pools.length === 1 && zfs.length ? Math.max(...zfs.map(d => d.avail)) : p.free;
        out.push({ key: `pool:${p.name}`, name: t('widgets.monitor.pool', { name: p.name }), used: p.alloc, total: p.size, free, pct: p.capacity, limit, critical, health: p.health,
          state: p.health !== 'ONLINE' || p.capacity >= critical ? 'bad' : p.capacity >= limit ? 'warn' : '', parts: p.datasets });
      }
    } else {
      // a core that does not report pools: mount points that share free space are one pool
      const by = new Map<number, typeof zfs>();
      for (const d of zfs) by.set(d.avail, [...(by.get(d.avail) ?? []), d]);
      for (const [avail, ds] of by) {
        const used = ds.reduce((s, d) => s + (d.total - d.avail), 0), total = used + avail, pct = total ? Math.round(used / total * 100) : 0;
        out.push({ key: `zfs:${avail}`, name: 'ZFS', used, total, free: avail, pct, state: '', parts: ds.map(d => ({ name: d.mount, used: d.total - d.avail })).sort((a, b) => b.used - a.used) });
      }
    }
    return out;
  });
  type Top = { name: string; ws: boolean; cpu: number; mem: number };
  type Tile = { label: string; value: string; line: string; points: string; stroke: string };
  const top = $derived(m ? [...m.instances.map((i): Top => ({ name: i.name, ws: true, cpu: i.cpu_pct, mem: i.mem_used })), ...m.containers.map((c): Top => ({ name: c.app ?? c.name, ws: false, cpu: c.cpu_pct, mem: c.mem_used }))].sort((a, b) => b.mem - a.mem).slice(0, 8) : []);
  const share = (v: Vol, used: number) => (v.total ? Math.max(1, Math.round(used / v.total * 100)) : 0);
</script>

{#snippet tile(x: Tile)}
  <span class="kicker">{x.label}</span>
  <span class="tv"><b>{x.value}</b><svg viewBox="0 0 200 40" preserveAspectRatio="none" aria-hidden="true"><polyline points={x.points} fill="none" stroke={x.stroke} stroke-width="2" vector-effect="non-scaling-stroke" /></svg></span>
  <span class="ts">{x.line}</span>
{/snippet}

{#if error && !m}<div class="muted">{t('widgets.monitor.noData', { error })}</div>
{:else if !m}<div class="muted">{t('widgets.monitor.collecting')}</div>
{:else}
  {@const cpu: Tile = { label: 'CPU', value: `${m.host.cpu_pct.toFixed(0)} %`, line: t('widgets.monitor.cpuLine', { cores: tn('widgets.monitor.cores', m.cores), load: m.host.load1.toFixed(2) }), points: spark(m.history_cpu, 100), stroke: 'var(--accent)' }}
  {@const ram: Tile = { label: 'RAM', value: `${memPct} %`, line: of(m.host.mem_used, m.host.mem_total), points: spark(m.history_mem, m.host.mem_total), stroke: 'var(--ok)' }}
  <div class="hm" class:page>
    <div class="tiles">
      {#if page}
        <div class="tile">{@render tile(cpu)}</div>
        <div class="tile">{@render tile(ram)}</div>
      {:else}
        <button class="tile tilebtn" onclick={() => wm.openSys('system')} title={t('widgets.monitor.openSystem')}>{@render tile(cpu)}</button>
        <button class="tile tilebtn" onclick={() => wm.openSys('system')} title={t('widgets.monitor.openSystem')}>{@render tile(ram)}</button>
      {/if}
    </div>
    <div class="stor">
      <div class="kicker">{t('widgets.monitor.storage')}</div>
      {#each vols as v (v.key)}
        <div class="vol" title={t('widgets.monitor.usedOf', { of: of(v.used, v.total), pct: v.pct })}>
          <div class="vh">
            <span class="vn">{v.name}{#if v.mount}{' '}<code>{v.mount}</code>{/if}{#if v.health && v.health !== 'ONLINE'}{' '}<span class="badge bad">{v.health}</span>{/if}</span>
            <span class="vf">{t('widgets.monitor.free', { size: fmt.bytes(v.free) })}</span>
          </div>
          <span class="meter {v.state}" role="img" aria-label="{v.pct}%"><i style="width: {v.pct}%"></i>{#if v.limit}<u style="left: {v.limit}%" title={t('widgets.monitor.poolRule', { full: v.limit, critical: v.critical ?? 95 })}></u>{/if}{#if v.critical}<u style="left: {v.critical}%"></u>{/if}</span>
          {#if v.limit !== undefined || v.parts.length}
            <div class="vs">
              <span class:hot={v.state !== ''}>{t('widgets.monitor.usedOf', { of: of(v.used, v.total), pct: v.pct })}</span>
              {#if v.critical && v.pct >= v.critical}<b class="hot crit">{t('widgets.monitor.poolCritical', { pct: v.critical })}</b>{:else if v.limit && v.pct >= v.limit}<b class="hot">{t('widgets.monitor.poolFull', { pct: v.limit })}</b>{/if}
            </div>
            {#if v.parts.length}
              <!-- what holds the pool: on the page only, the widget has no room for it -->
              <div class="parts">
                {#each v.parts as d (d.name)}
                  <div class="part"><span class="pn">{d.name}</span><span class="pb"><i style="width: {share(v, d.used)}%"></i></span><span class="pu">{fmt.bytes(d.used)}</span></div>
                {/each}
              </div>
            {/if}
          {/if}
        </div>
      {/each}
    </div>
    <div class="top">
      <div class="kicker">{t('widgets.monitor.topMem')}</div>
      <div class="trs">
      {#each top as r (r.name + r.ws)}
        <div class="tr"><span class="tn">{#if r.ws}<Glyph name="cube" size={13} />{/if}<span>{r.name}</span></span><span class="tc">{r.cpu.toFixed(1)} %</span><span class="tm">{fmt.bytes(r.mem)}</span></div>
      {/each}
      </div>
    </div>
    <div class="foot">{t('widgets.monitor.summary', { uptime: uptime(m.host.uptime_s), containers: m.containers.length, instances: m.instances.length })}</div>
  </div>
{/if}

<style>
  .hm { display: flex; flex-direction: column; gap: calc(12px * var(--sp)); min-width: 0; }
  /* two tiles: the figure, its history next to it, one line of detail */
  .tiles { display: grid; grid-template-columns: repeat(2, minmax(0, 1fr)); gap: calc(8px * var(--sp)); }
  .tile { display: flex; flex-direction: column; gap: 3px; min-width: 0; padding: calc(9px * var(--sp)) calc(11px * var(--sp)); text-align: left; background: var(--fill); border: 1px solid transparent; border-radius: var(--r-sm); font-weight: 400; color: inherit; }
  button.tile { cursor: pointer; }
  button.tile:hover { background: var(--fill-2); border-color: transparent; }
  .tv { display: flex; align-items: center; gap: 10px; min-width: 0; }
  .tv b { flex: none; font-size: 1.35rem; line-height: 1.15; font-weight: 600; font-variant-numeric: tabular-nums; white-space: nowrap; }
  .tv svg { flex: 1; min-width: 0; height: 26px; display: block; }
  .ts { color: var(--muted); font-size: .78rem; line-height: 1.3; font-variant-numeric: tabular-nums; white-space: nowrap; overflow: hidden; text-overflow: ellipsis; }

  .stor, .top { display: flex; flex-direction: column; gap: calc(8px * var(--sp)); min-width: 0; }
  .vol { display: flex; flex-direction: column; gap: 5px; min-width: 0; }
  .vh { display: flex; align-items: baseline; justify-content: space-between; gap: 10px; font-size: .88rem; }
  .vn { min-width: 0; overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }
  .vf { flex: none; font-variant-numeric: tabular-nums; white-space: nowrap; }
  .vs { display: flex; flex-wrap: wrap; gap: 2px 10px; color: var(--muted); font-size: .78rem; line-height: 1.3; font-variant-numeric: tabular-nums; }
  .vs .hot { color: var(--warn); }
  .vs b.hot { font-weight: 600; }
  .vs b.crit, .vol:has(.meter.bad) .vs .hot { color: var(--bad); }
  /* what holds the pool: a name, its share of the pool as a thin bar, the size */
  .parts { display: grid; grid-template-columns: minmax(0, auto) minmax(40px, 1fr) auto; align-items: center; gap: 3px 10px; font-size: .78rem; color: var(--muted); font-variant-numeric: tabular-nums; }
  .part { display: contents; }
  .pn { min-width: 0; overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }
  .pb { display: block; height: 3px; border-radius: 2px; background: var(--fill); }
  .pb i { display: block; height: 100%; max-width: 100%; border-radius: 2px; background: color-mix(in oklab, var(--ink) 34%, transparent); }
  .pu { text-align: right; white-space: nowrap; }

  .trs { display: flex; flex-direction: column; min-width: 0; }
  .tr { display: grid; grid-template-columns: minmax(0, 1fr) auto 5.6em; align-items: center; gap: 10px; width: 100%; box-sizing: border-box; height: 26px; border-top: 1px solid var(--card-line); font-size: .84rem; font-variant-numeric: tabular-nums; }
  .tr:first-child { border-top: 0; }
  .tn { display: flex; align-items: center; gap: 6px; min-width: 0; }
  .tn span { overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }
  .tc { color: var(--muted); text-align: right; }
  .tm { text-align: right; }
  .foot { color: var(--muted); font-size: .76rem; font-variant-numeric: tabular-nums; }

  /* The widget is as tall as its frame: tiles and volumes keep their height, the memory list takes what is left and
     shows as many whole rows as fit — a row that does not fit wraps into a column that is cut off. On a phone the
     widget has no height of its own and the list is whole. */
  .hm:not(.page) { height: 100%; gap: calc(10px * var(--sp)); }
  .hm:not(.page) .parts { display: none; }
  .hm:not(.page) .top { flex: 1 1 auto; min-height: 0; }
  .hm:not(.page) .trs { flex: 1 1 auto; min-height: 0; flex-wrap: wrap; overflow: hidden; align-content: flex-start; column-gap: 24px; }
  .hm:not(.page) .tiles, .hm:not(.page) .stor, .hm:not(.page) .foot, .hm:not(.page) .top > .kicker { flex: none; }
  @container widget (max-width: 300px) { .tc { display: none; } .tr { grid-template-columns: minmax(0, 1fr) 5.6em; } }
  @container widget (max-width: 230px) { .tiles { grid-template-columns: minmax(0, 1fr); } }

  /* the System window: tiles and the memory list on the left, storage with all of its datasets on the right */
  .hm.page { display: grid; grid-template-columns: minmax(0, 1fr) minmax(0, 1fr); grid-template-areas: "tiles stor" "top stor" "foot foot"; align-items: start; gap: calc(16px * var(--sp)) calc(28px * var(--sp)); }
  .hm.page .tiles { grid-area: tiles; } .hm.page .stor { grid-area: stor; } .hm.page .top { grid-area: top; } .hm.page .foot { grid-area: foot; }
  @container win (max-width: 760px) { .hm.page { grid-template-columns: minmax(0, 1fr); grid-template-areas: "tiles" "stor" "top" "foot"; } }
</style>
