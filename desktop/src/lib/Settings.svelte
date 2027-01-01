<script lang="ts">
  import type { BackupStatus, BackupConfig } from './api';
  let bk = $state<BackupStatus | null>(null);
  let bkBusy = $state('');
  let bkMsg = $state('');
  async function loadBk() { try { bk = await api.backups(); } catch (e) { bkMsg = String(e); } }
  async function saveBk(c: BackupConfig) { try { await api.setBackups(c); bkMsg = t('common.saved'); await loadBk(); } catch (e) { bkMsg = String(e); } }
  async function runBk(label: string, f: () => Promise<unknown>) { bkBusy = label; bkMsg = ''; try { const r = await f() as Record<string, unknown>; bkMsg = r?.restic_error ? t('settings.bk.snapshotRestic', { error: String(r.restic_error) }) : t('common.ready'); } catch (e) { bkMsg = String(e); } finally { bkBusy = ''; await loadBk(); } }
  $effect(() => { loadBk(); });
  let coderPw = $state<string | null>(null);
  // agent accounts: keys and proxies are variables, subscriptions are sign-in files taken from the workspace
  import type { Account } from './api';
  let accs = $state<Account[]>([]);
  let projs = $state<string[]>([]);
  let accMsg = $state('');
  let na = $state({ provider: 'claude', kind: 'api_key', label: '', key: '', token: '' });
  let imp = $state({ provider: 'codex', project: '' });
  async function loadAccs() { try { accs = (await api.accounts()).accounts; const ps = await api.projects(); projs = ps.filter(p => p.workspace?.status === 'running').map(p => p.name); if (!imp.project && projs.length) imp.project = projs[0]; } catch (e) { accMsg = String(e); } }
  $effect(() => { loadAccs(); });
  function accEnv(): Record<string, string> {
    const anth = na.provider === 'claude' || na.provider === 'anthropic';
    if (na.kind === 'proxy') return anth ? { ANTHROPIC_BASE_URL: na.key.trim(), ANTHROPIC_AUTH_TOKEN: na.token.trim() } : { OPENAI_BASE_URL: na.key.trim(), OPENAI_API_KEY: na.token.trim() };
    if (na.provider === 'openrouter') return { OPENAI_API_KEY: na.key.trim(), OPENAI_BASE_URL: 'https://openrouter.ai/api/v1' };
    return anth ? { ANTHROPIC_API_KEY: na.key.trim() } : { OPENAI_API_KEY: na.key.trim() };
  }
  async function addAcc() { accMsg = ''; try { await api.accountCreate({ provider: na.provider, kind: na.kind, label: na.label, env: accEnv() }); na = { ...na, label: '', key: '', token: '' }; await loadAccs(); } catch (e) { accMsg = String(e); } }
  async function importAcc() { accMsg = ''; try { const a = await api.accountImport({ provider: imp.provider, project: imp.project }); accMsg = a.label; await loadAccs(); } catch (e) { accMsg = String(e); } }
  async function delAcc(id: string) { if (!confirm(t('settings.accountDeleteConfirm'))) return; try { await api.accountDelete(id); await loadAccs(); } catch (e) { accMsg = String(e); } }
  import { wm } from './windows.svelte';
  import { toAgentsSettings } from './mode';
  import { ACCENTS, BACKGROUNDS, THEMES, themeMatches, backgroundBrand, apply, saveLocal, saveRemote, pickScheme, pickMode, pickTheme, resetAppearance, syncLink, drawnMode, type Appearance } from './theme';
  import { SCHEMES, SCHEME_ACCENTS, type Scheme } from './schemes';
  import { api, type SystemStatus } from './api';
  import Dropdown from './Dropdown.svelte';
  import { t, tn, fmt, LANGS, LANG_NAMES } from './i18n.svelte';
  let { appearance = $bindable() }: { appearance: Appearance } = $props();
  let status = $state<SystemStatus | null>(null);
  let saved = $state('');
  let timer: ReturnType<typeof setTimeout> | undefined;
  $effect(() => { api.status().then(s => status = s).catch(() => {}); });
  // any change — apply at once, save locally and in the core (with a delay, so as not to spam while a slider moves)
  $effect(() => {
    const a = $state.snapshot(appearance);
    apply(a); saveLocal(a);
    clearTimeout(timer); timer = setTimeout(async () => { await saveRemote(a); saved = t('common.saved') + ' ' + fmt.time(new Date(), { hour: '2-digit', minute: '2-digit', second: '2-digit' }); }, 500);
  });
  function reset() { appearance = resetAppearance(appearance); }
  function set<K extends keyof Appearance>(k: K, v: Appearance[K]) { appearance = { ...appearance, [k]: v }; }
  function applyTheme(t: (typeof THEMES)[number]) { appearance = pickTheme(appearance, t); }
  // the colour schemes shared with "Agents" ("Colour schemes"): the cards show the scheme in the mode in use, as in
  // "Agents"
  const mode = $derived(drawnMode(appearance));
  const curScheme = $derived(SCHEMES.find(s => s.id === appearance.scheme));
  const schemeName = (s: Scheme) => (s.labelKey ? t(s.labelKey) : s.label);
  // "Own theme for the Desktop" off again: the shared choice comes back whole, whatever was chosen here meanwhile
  function toggleOwn() { const next = { ...appearance, ownScheme: !appearance.ownScheme }; appearance = (!next.ownScheme && syncLink(next, true)) || next; }
  // the umbrel look: Umbrel scenes have a brand color, it becomes the accent together with the wallpaper
  // (as in umbrelOS)
  function setBackground(id: string) { const brand = backgroundBrand(id); appearance = { ...appearance, background: id, ...(appearance.look === 'umbrel' && brand ? { accent: brand } : {}) }; }
  // The page: every section one under another, a list of them on the left (on top in a narrow window) that scrolls to a
  // section and shows where the reader is.
  const SECTIONS = [['look', 'settings.sec.look'], ['text', 'settings.sec.text'], ['desktop', 'settings.sec.desktop'], ['lang', 'lang.title'], ['backups', 'settings.bk.title'], ['accounts', 'settings.accounts'], ['devices', 'settings.devices'], ['system', 'sys.system']] as const;
  let current = $state<string>('look');
  let root = $state<HTMLElement | null>(null);
  const scroller = () => (root?.closest('.body') as HTMLElement | null) ?? null;
  // how far below the top of the window a section stops: under the list when the list lies across the top
  const lead = () => { const nav = root?.querySelector('.snav') as HTMLElement | null; return nav && getComputedStyle(nav).flexDirection === 'row' ? nav.offsetHeight + 10 : 4; };
  function go(id: string) {
    const sc = scroller(), el = root?.querySelector(`#set-${id}`) as HTMLElement | null; if (!sc || !el) return;
    current = id;
    sc.scrollTo({ top: Math.max(0, el.getBoundingClientRect().top - sc.getBoundingClientRect().top + sc.scrollTop - lead()), behavior: appearance.reduceMotion ? 'auto' : 'smooth' });
  }
  $effect(() => {
    const sc = scroller(); if (!sc) return;
    const spy = () => {
      const top = sc.getBoundingClientRect().top + lead() + 40; let cur: string = SECTIONS[0][0];
      for (const [id] of SECTIONS) { const el = root?.querySelector(`#set-${id}`); if (el && el.getBoundingClientRect().top <= top) cur = id; }
      // the end of the page belongs to the last section even when it is too short to reach the top
      current = sc.scrollTop + sc.clientHeight >= sc.scrollHeight - 2 ? SECTIONS[SECTIONS.length - 1][0] : cur;
    };
    sc.addEventListener('scroll', spy, { passive: true }); return () => sc.removeEventListener('scroll', spy);
  });
  // the pool the snapshots live in: its fill level is what stops them (backup.rs), so it is shown next to the schedule
  let pool = $state<{ name: string; capacity: number; limit: number; critical: number } | null>(null);
  $effect(() => { api.monitor().then(m => { const p = m.pools?.[0]; pool = p ? { name: p.name, capacity: p.capacity, limit: m.pool_full_pct || 85, critical: m.pool_critical_pct || 95 } : null; }).catch(() => {}); });
  const onOff = (v: boolean) => ({ class: `switch${v ? ' on' : ''}`, role: 'switch' as const, 'aria-checked': v });
  const previewBg = (t: (typeof THEMES)[number]) => { const b = BACKGROUNDS.find(x => x.id === t.set.background); const m = t.set.mode === 'light' ? 'light' : 'dark'; return b ? (b.id.startsWith('umbrel') ? 'linear-gradient(180deg, #3b1a4e 0%, #d4553f 58%, #2e1b3a 100%)' : b.id.startsWith('monolith') ? (m === 'light' ? '#dfe6ff' : '#0f1424') : b[m]) : (m === 'light' ? '#f4f6f7' : '#121416'); };
</script>

<div class="settings" bind:this={root}>
  <nav class="snav" aria-label={t('sys.settings')}>
    {#each SECTIONS as [id, title] (id)}<button class="plain" class:on={current === id} aria-current={current === id ? 'true' : undefined} onclick={() => go(id)}>{t(title)}</button>{/each}
    <span class="saved">{saved}</span>
  </nav>

  <div class="scontent">
    <section class="sect" id="set-look">
      <div class="sh"><h2>{t('settings.sec.look')}</h2></div>
      <div class="card">
        <div class="ch"><span class="kicker">{t('settings.themes')}</span><span class="muted">{t('settings.themesHint')}</span></div>
        <div class="thm">
          {#each THEMES as th (th.id)}
            <button class="thm-card" class:active={themeMatches(appearance, th)} onclick={() => applyTheme(th)} title={t(th.hint)}>
              <span class="thm-prev" style="background:{previewBg(th)}; color:{th.set.mode === 'light' ? '#14181b' : '#f2f4f4'}">
                <span class="thm-panel" style="background:{th.set.look === 'retro' ? '#c0c0c0' : th.set.surface === 'glass' ? (th.set.mode === 'light' ? 'rgba(255,255,255,.55)' : 'rgba(255,255,255,.12)') : th.set.surface === 'oled' ? '#0a0a0d' : (th.set.mode === 'light' ? '#fff' : '#171c1f')}; border-color:{th.set.look === 'retro' ? '#fff #808080 #808080 #fff' : th.set.contrast === 'high' ? (th.set.mode === 'light' ? '#000' : '#fff') : 'rgba(255,255,255,.18)'}; border-radius:{th.set.look === 'retro' ? '0' : th.set.radius === 'sharp' ? '2px' : th.set.radius === 'round' ? '10px' : '6px'}">
                  <span class="thm-dot" style="background:{th.set.accent}"></span><span class="thm-line" style="background:currentColor; opacity:.7"></span><span class="thm-line" style="background:currentColor; opacity:.35; width:60%"></span>
                </span>
              </span>
              <span class="thm-name">{t(th.label)}</span>
              <span class="thm-hint">{t(th.hint)}</span>
            </button>
          {/each}
        </div>
      </div>
      <div class="card">
        <div class="ch"><span class="kicker">{t('theme.scheme')}</span><span class="muted">{t('theme.schemeHint')}</span></div>
        <div class="thm sch">
          {#each SCHEMES as s (s.id)}
            {@const c = s[mode]}
            <button class="sch-card" class:active={appearance.scheme === s.id} data-scheme-card={s.id} aria-pressed={appearance.scheme === s.id} aria-label={t('theme.chooseScheme', { name: schemeName(s) })} title={t(s.hint)} onclick={() => appearance = pickScheme(appearance, s.id)}>
              <span class="sch-prev" aria-hidden="true" style="--pb:{c.bg}; --pp:{c.panel}; --pf:{c.fg}; --pa:{c.accent}"><span class="sp-side"><i></i><i></i><i></i></span><span class="sp-main"><i></i><i></i><i></i></span><span class="sp-btn"></span></span>
              <span class="thm-name">{schemeName(s)}</span>
              <span class="thm-hint">{t(s.hint)}</span>
            </button>
          {/each}
        </div>
        <div class="srow lone">
          <div class="sl"><b>{t('settings.ownScheme')}</b><span>{t(appearance.ownScheme ? 'settings.ownSchemeOn' : 'settings.ownSchemeOff')}</span></div>
          <div class="sc"><button {...onOff(!!appearance.ownScheme)} aria-label={t('settings.ownScheme')} onclick={toggleOwn}></button></div>
        </div>
      </div>
      <div class="card">
        <div class="srow">
          <div class="sl"><b>{t('settings.modeLabel')}</b><span>{t('settings.mode.systemHint')}</span></div>
          <div class="sc"><span class="segc">{#each [['dark', t('settings.mode.dark')], ['light', t('settings.mode.light')], ['system', t('settings.mode.system')]] as [v, l]}<button class="sg" class:on={appearance.mode === v} onclick={() => appearance = pickMode(appearance, v as Appearance['mode'])}>{l}</button>{/each}</span></div>
        </div>
        <div class="srow">
          <div class="sl"><b>{t('settings.accent')}</b></div>
          <div class="sc">
            {#if curScheme}
              <!-- under a scheme the accent is chosen as in "Agents": the scheme's own or one of four -->
              <span class="segc accs">
                <button class="sg" class:on={(appearance.schemeAccent ?? 'scheme') === 'scheme'} aria-pressed={(appearance.schemeAccent ?? 'scheme') === 'scheme'} onclick={() => set('schemeAccent', 'scheme')}><i class="adot" style="background:{curScheme[mode].accent}"></i>{t('theme.accent.scheme')}</button>
                {#each SCHEME_ACCENTS as ac (ac.id)}<button class="sg" class:on={appearance.schemeAccent === ac.id} aria-pressed={appearance.schemeAccent === ac.id} onclick={() => set('schemeAccent', ac.id)}><i class="adot" style="background:{ac[mode]}"></i>{t(ac.key)}</button>{/each}
              </span>
            {:else}
              {#each ACCENTS as c}<button class="swatch" class:active={appearance.accent.toLowerCase() === c.toLowerCase()} style="background:{c}" title={c} aria-label={c} onclick={() => set('accent', c)}></button>{/each}
              <label class="own">{t('settings.accentCustom')} <input type="color" value={appearance.accent} oninput={(e) => set('accent', (e.currentTarget as HTMLInputElement).value)} /></label>
            {/if}
          </div>
        </div>
        <div class="srow">
          <div class="sl"><b>{t('settings.contrast')}</b></div>
          <div class="sc"><span class="segc"><button class="sg" class:on={appearance.contrast === 'normal'} onclick={() => set('contrast', 'normal')}>{t('settings.contrast.normal')}</button><button class="sg" class:on={appearance.contrast === 'high'} onclick={() => set('contrast', 'high')}>{t('settings.contrast.high')}</button></span></div>
        </div>
        <div class="srow">
          <div class="sl"><b>{t('settings.transparency')}</b></div>
          <div class="sc"><button {...onOff(appearance.transparency)} aria-label={t('settings.transparency')} onclick={() => set('transparency', !appearance.transparency)}></button></div>
        </div>
      </div>
      <div class="card">
        <div class="ch"><span class="kicker">{t('settings.background')}</span></div>
        <div class="bgs">
          {#each BACKGROUNDS as b}
            <button class="bg" class:active={appearance.background === b.id} onclick={() => setBackground(b.id)}>
              <span class="bg-preview" style="background:{b.id === 'custom' ? 'repeating-linear-gradient(45deg, var(--panel-2) 0 6px, transparent 6px 12px)' : (b.top ? b.top[appearance.mode === 'light' ? 'light' : 'dark'] + ', ' : '') + b[appearance.mode === 'light' ? 'light' : 'dark']}"></span>
              <span>{t(b.label)}</span>
            </button>
          {/each}
        </div>
        {#if appearance.background === 'custom'}
          <input class="bgurl" placeholder={t('settings.bgUrlPlaceholder')} value={appearance.backgroundUrl} oninput={(e) => set('backgroundUrl', (e.currentTarget as HTMLInputElement).value)} />
        {/if}
        <div class="srow lone">
          <div class="sl"><b>{t('settings.blur')}</b>{#if BACKGROUNDS.find(b => b.id === appearance.background)?.top}<span>{t('settings.blurMarkHint')}</span>{/if}</div>
          <div class="sc range"><input type="range" min="0" max="20" step="1" value={appearance.backgroundBlur} aria-label={t('settings.blur')} oninput={(e) => set('backgroundBlur', +(e.currentTarget as HTMLInputElement).value)} /><output>{appearance.backgroundBlur}px</output></div>
        </div>
      </div>
    </section>

    <section class="sect" id="set-text">
      <div class="sh"><h2>{t('settings.sec.text')}</h2></div>
      <div class="card">
        <div class="srow">
          <div class="sl"><b>{t('settings.textScale')}</b></div>
          <div class="sc range"><input type="range" min="0.85" max="1.3" step="0.05" value={appearance.textScale} aria-label={t('settings.textScale')} oninput={(e) => set('textScale', +(e.currentTarget as HTMLInputElement).value)} /><output>{Math.round(appearance.textScale * 100)}%</output></div>
        </div>
        <div class="srow">
          <div class="sl"><b>{t('settings.density')}</b></div>
          <div class="sc"><span class="segc">{#each [['compact', t('settings.density.compact')], ['normal', t('settings.density.normal')], ['comfortable', t('settings.density.comfortable')]] as [v, l]}<button class="sg" class:on={appearance.density === v} onclick={() => set('density', v as Appearance['density'])}>{l}</button>{/each}</span></div>
        </div>
        <div class="srow">
          <div class="sl"><b>{t('settings.font')}</b></div>
          <div class="sc"><Dropdown value={appearance.font} ariaLabel={t('settings.fontAria')} onchange={(v) => set('font', v as Appearance['font'])} options={[{ value: 'system', label: t('settings.font.system') }, { value: 'humanist', label: t('settings.font.humanist') }, { value: 'grotesk', label: t('settings.font.grotesk') }, { value: 'mono', label: t('settings.font.mono') }]} style="min-width: 17em" /></div>
        </div>
        <div class="srow">
          <div class="sl"><b>{t('settings.radius')}</b></div>
          <div class="sc"><span class="segc">{#each [['sharp', t('settings.radius.sharp')], ['normal', t('settings.radius.normal')], ['round', t('settings.radius.round')]] as [v, l]}<button class="sg" class:on={appearance.radius === v} onclick={() => set('radius', v as Appearance['radius'])}>{l}</button>{/each}</span></div>
        </div>
        <div class="srow">
          <div class="sl"><b>{t('settings.iconSize')}</b></div>
          <div class="sc"><span class="segc">{#each [['small', t('settings.iconSize.small')], ['medium', t('settings.iconSize.medium')], ['large', t('settings.iconSize.large')]] as [v, l]}<button class="sg" class:on={appearance.iconSize === v} onclick={() => set('iconSize', v as Appearance['iconSize'])}>{l}</button>{/each}</span></div>
        </div>
        <div class="srow">
          <div class="sl"><b>{t('settings.reduceMotion')}</b></div>
          <div class="sc"><button {...onOff(appearance.reduceMotion)} aria-label={t('settings.reduceMotion')} onclick={() => set('reduceMotion', !appearance.reduceMotion)}></button></div>
        </div>
      </div>
    </section>

    <section class="sect" id="set-desktop">
      <div class="sh"><h2>{t('settings.sec.desktop')}</h2></div>
      <div class="card">
        <div class="srow">
          <div class="sl"><b>{t('settings.saver')}</b><span>{t('settings.saverHint')}</span></div>
          <div class="sc"><Dropdown value={String(appearance.screensaver ?? 10)} ariaLabel={t('settings.saverAria')} onchange={(v) => set('screensaver', Number(v) as Appearance['screensaver'])} options={[{ value: '0', label: t('settings.saver.off') }, ...[1, 5, 10, 30].map(n => ({ value: String(n), label: tn('settings.saver.after', n) }))]} style="min-width: 14em" /></div>
        </div>
        <div class="srow">
          <div class="sl"><b>{t('settings.taskbarPinned')}</b><span>{t('settings.taskbarPinnedHint')}</span></div>
          <div class="sc"><button {...onOff(!!appearance.taskbarPinned)} aria-label={t('settings.taskbarPinned')} onclick={() => set('taskbarPinned', !appearance.taskbarPinned)}></button></div>
        </div>
        <div class="srow">
          <div class="sl"><b>{t('settings.showIps')}</b></div>
          <div class="sc"><button {...onOff(appearance.showWorkspaceIps)} aria-label={t('settings.showIps')} onclick={() => set('showWorkspaceIps', !appearance.showWorkspaceIps)}></button></div>
        </div>
      </div>
    </section>

    <section class="sect" id="set-lang">
      <div class="sh"><h2>{t('lang.title')}</h2></div>
      <div class="card">
        <div class="srow wide">
          <div class="sc"><span class="segc"><button class="sg" class:on={(appearance.language ?? 'auto') === 'auto'} data-lang="auto" onclick={() => set('language', 'auto')}>{t('lang.auto')}</button>{#each LANGS as l}<button class="sg" class:on={appearance.language === l} data-lang={l} lang={l} onclick={() => set('language', l)}>{LANG_NAMES[l]}</button>{/each}</span></div>
          <div class="sl"><span>{t('lang.hint')}</span></div>
        </div>
      </div>
    </section>

    <section class="sect backups" id="set-backups">
      <div class="sh"><h2>{t('settings.bk.title')}</h2>{#if bk?.running}<span class="muted">{t('settings.bk.running')}</span>{/if}</div>
      <div class="card">
        <!-- the pool comes from the monitor at once; the rest waits for the core's answer about backups -->
        {#if pool}
          <div class="srow">
            <div class="sl"><b>{t('settings.bk.pool', { name: pool.name, pct: pool.capacity })}</b><span class:hot={pool.capacity >= pool.critical} class:warm={pool.capacity >= pool.limit && pool.capacity < pool.critical}>{pool.capacity >= pool.critical ? t('widgets.monitor.poolCritical', { pct: pool.critical }) : pool.capacity >= pool.limit ? t('widgets.monitor.poolFull', { pct: pool.limit }) : t('widgets.monitor.poolRule', { full: pool.limit, critical: pool.critical })}</span></div>
            <div class="sc"><span class="meter poolm {pool.capacity >= pool.critical ? 'bad' : pool.capacity >= pool.limit ? 'warn' : ''}" role="img" aria-label="{pool.capacity}%"><i style="width: {pool.capacity}%"></i><u style="left: {pool.limit}%"></u><u style="left: {pool.critical}%"></u></span></div>
          </div>
        {/if}
        {#if !bk}
          <div class="srow"><div class="sl"><span>{bkMsg || t('common.loading')}</span></div></div>
        {:else}
          <div class="srow">
            <div class="sl"><b>{bk.config.restic ? t('settings.bk.scheduledRestic') : t('settings.bk.scheduled')}</b><span>{t('settings.bk.policy', { hourly: bk.config.hourly, daily: bk.config.daily, weekly: bk.config.weekly })} {bk.config.remote ? t('settings.bk.resticInRemote', { repo: bk.restic_repo, remote: bk.config.remote }) : t('settings.bk.resticIn', { repo: bk.restic_repo })}</span></div>
            <div class="sc"><button {...onOff(bk.config.enabled)} aria-label={t('settings.bk.scheduled')} onclick={() => saveBk({ ...bk!.config, enabled: !bk!.config.enabled })}></button></div>
          </div>
          <div class="srow">
            <div class="sl"><b>{t('settings.bk.keep')}</b></div>
            <div class="sc keep">
              <label>{t('settings.bk.hourly')} <input type="number" min="0" max="168" value={bk.config.hourly} onchange={(e) => saveBk({ ...bk!.config, hourly: +(e.currentTarget as HTMLInputElement).value })} /></label>
              <label>{t('settings.bk.daily')} <input type="number" min="0" max="60" value={bk.config.daily} onchange={(e) => saveBk({ ...bk!.config, daily: +(e.currentTarget as HTMLInputElement).value })} /></label>
              <label>{t('settings.bk.weekly')} <input type="number" min="0" max="52" value={bk.config.weekly} onchange={(e) => saveBk({ ...bk!.config, weekly: +(e.currentTarget as HTMLInputElement).value })} /></label>
            </div>
          </div>
          <div class="srow">
            <div class="sl"><b>{t('settings.bk.resticNightly')}</b><span>restic: {#if !bk.restic_installed}{t('settings.bk.resticMissing')} (apt install restic){:else}{tn('settings.bk.resticCopies', bk.restic_snapshots, { size: fmt.bytes(bk.restic_size) })}{/if}{#if bk.last?.restic}{' · '}{t('settings.bk.lastRestic', { at: bk.last.restic.at ? fmt.dateTime(bk.last.restic.at) : '' })} {bk.last.restic.ok === false ? t('settings.bk.resticError', { error: bk.last.restic.error ?? '' }) : ''}{/if}</span></div>
            <div class="sc"><button {...onOff(bk.config.restic)} aria-label={t('settings.bk.resticNightly')} onclick={() => saveBk({ ...bk!.config, restic: !bk!.config.restic })}></button></div>
          </div>
          <div class="srow">
            <div class="sl"><b>{t('settings.bk.remote')}</b></div>
            <div class="sc"><input class="remote" placeholder={t('settings.bk.remotePlaceholder')} aria-label={t('settings.bk.remote')} value={bk.config.remote} onchange={(e) => saveBk({ ...bk!.config, remote: (e.currentTarget as HTMLInputElement).value.trim() })} /></div>
          </div>
          <div class="srow wide">
            <div class="tscroll"><table class="bktab">
              <thead><tr><th>{t('settings.bk.colDataset')}</th><th>{t('settings.bk.colData')}</th><th>{t('settings.bk.colSnapshots')}</th><th>{t('settings.bk.colSnapUsed')}</th><th>{t('settings.bk.colLast')}</th></tr></thead>
              <tbody>{#each bk.datasets as d}<tr><td><code>{d.name}</code> <span class="muted small">{d.mountpoint}</span></td><td>{fmt.bytes(d.used)}</td><td>{d.snapshots}</td><td>{fmt.bytes(d.snapshots_used)}</td><td>{d.last ? fmt.dateTime(d.last * 1000) : '—'}</td></tr>{/each}</tbody>
            </table></div>
          </div>
          <div class="srow">
            <div class="sl"><span>{#if bk.last?.snapshot}{t('settings.bk.lastSnapshot', { at: fmt.dateTime(bk.last.snapshot.at), kind: bk.last.snapshot.kind })}. {/if}{t('settings.bk.note')}</span>{#if bkMsg}<span class="msg">{bkMsg}</span>{/if}</div>
            <div class="sc">
              <button disabled={bkBusy !== '' || bk.running} onclick={() => runBk('snapshot', () => api.backupSnapshot())}>{bkBusy === 'snapshot' ? t('settings.bk.snapshotBusy') : t('settings.bk.snapshotNow')}</button>
              <button disabled={bkBusy !== '' || bk.running || !bk.restic_installed} onclick={() => runBk('restic', () => api.backupRun())}>{bkBusy === 'restic' ? t('settings.bk.resticBusy') : t('settings.bk.resticNow')}</button>
            </div>
          </div>
        {/if}
      </div>
    </section>

    <section class="sect" id="set-accounts">
      <div class="sh"><h2>{t('settings.accounts')}</h2></div>
      <div class="card">
        <p class="hint">{t('settings.accountsHint')}</p>
        <div class="accs">
          {#each accs as a (a.id)}
            <div class="acc">
              <b>{a.label}</b><span class="badge">{a.provider}</span>
              <span class="ad">{[a.kind, a.files.join(', '), a.env_keys.join(', '), a.imported_from ?? ''].filter(Boolean).join(' · ')}</span>
              <button class="danger" onclick={() => delAcc(a.id)}>{t('common.delete')}</button>
            </div>
          {/each}
          {#if !accs.length}<div class="muted">{t('settings.accountsNone')}</div>{/if}
        </div>
        <div class="accadd">
          <select bind:value={na.provider} aria-label={t('settings.accountProvider')}><option value="claude">Claude Code</option><option value="codex">Codex</option><option value="anthropic">Anthropic API</option><option value="openai">OpenAI API</option><option value="openrouter">OpenRouter</option></select>
          <select bind:value={na.kind} aria-label={t('settings.accountKind')}><option value="api_key">{t('settings.kindApiKey')}</option><option value="proxy">{t('settings.kindProxy')}</option></select>
          <input placeholder={t('settings.accountLabel')} aria-label={t('settings.accountLabel')} bind:value={na.label} />
          <input class="key" placeholder={na.kind === 'proxy' ? 'https://…' : t('settings.accountKey')} bind:value={na.key} />
          {#if na.kind === 'proxy'}<input placeholder={t('settings.accountToken')} bind:value={na.token} />{/if}
          <button class="primary" disabled={!na.label.trim() || !na.key.trim()} onclick={addAcc}>{t('settings.accountAdd')}</button>
        </div>
        <div class="accimp">
          <span class="muted">{t('settings.accountImport')}</span>
          <select bind:value={imp.provider}><option value="codex">Codex (ChatGPT)</option><option value="claude">Claude (claude.ai)</option><option value="gate">gate</option></select>
          <select bind:value={imp.project}>{#each projs as p}<option value={p}>{p}</option>{/each}</select>
          <button disabled={!imp.project} onclick={importAcc}>{t('settings.accountImportBtn')}</button>
          {#if accMsg}<span class="muted msg">{accMsg}</span>{/if}
        </div>
      </div>
    </section>

    <section class="sect" id="set-devices">
      <div class="sh"><h2>{t('settings.devices')}</h2></div>
      <div class="card devs">
        {#if status}
          <div class="srow">
            <div class="sl"><b>Entry Point</b></div>
            <div class="sc"><code>https://{status.edge_host}</code></div>
          </div>
          <div class="srow wide">
            <div class="sl"><b>Coder</b><span>{t('settings.dev.coderHint')}</span></div>
            <div class="sc coder">
              <a href={status.coder_url} target="_blank" rel="noopener">{status.coder_url}</a>
              {#if status.coder_user}<span>{t('settings.dev.login')} <code>{status.coder_user}</code></span>{/if}
              {#if status.coder_password_set}
                <span>{t('settings.dev.password')} <code>{coderPw ?? '••••••••'}</code></span>
                <button title={coderPw ? t('settings.dev.hide') : t('settings.dev.show')} onclick={async () => { if (coderPw) { coderPw = null; return; } try { coderPw = (await api.coderCredentials()).password; } catch (e) { alert(String(e)); } }}>{coderPw ? '🙈' : '👁'}</button>
                <button title={t('settings.dev.copyPassword')} onclick={async () => { try { navigator.clipboard?.writeText((await api.coderCredentials()).password); } catch (e) { alert(String(e)); } }}>⧉</button>
              {:else}<span title={t('settings.dev.pwUnknownTitle')}>{t('settings.dev.pwUnknown')}</span>{/if}
            </div>
          </div>
          <div class="srow wide">
            <div class="sl"><b>{t('settings.dev.cert')}</b><span>{t('settings.dev.caIntro')} <a href="/api/ca.crt">{t('settings.dev.caDownload')}</a> {t('settings.dev.caTrust')}</span></div>
            <dl class="os">
              <dt>Windows</dt><dd>{t('settings.dev.win')} <code>certutil -addstore -f Root cloudos-ca.crt</code>. {t('settings.dev.winRestart')}</dd>
              <dt>macOS</dt><dd>{t('settings.dev.mac')}</dd>
              <dt>iPhone</dt><dd>{t('settings.dev.iphone')}</dd>
              <dt>Android</dt><dd>{t('settings.dev.android')}</dd>
              <dt>Firefox</dt><dd>{t('settings.dev.ff1')} <a href="/api/ca.crt">cloudos-ca.crt</a> {t('settings.dev.ff2')} <code>security.enterprise_roots.enabled</code> {t('settings.dev.ff3')}</dd>
            </dl>
          </div>
          <div class="srow wide">
            <div class="sl"><b>{t('settings.dev.noOpen')} <code>{status.edge_host}</code></b><span>{t('settings.dev.noOpenText')}{#if status.edge_alt_hosts?.length}{' '}{t('settings.dev.altHosts')} {#each status.edge_alt_hosts as h}<a href="https://{h}/">https://{h}/</a>{' '}{/each}{/if}</span></div>
          </div>
        {:else}
          <div class="muted">{t('common.loading')}</div>
        {/if}
      </div>
    </section>

    <section class="sect" id="set-system">
      <div class="sh"><h2>{t('sys.system')}</h2></div>
      <div class="card">
        <div class="srow">
          <div class="sl">
            <b>AgentVerse OS {status?.version ?? '…'}{#if status?.build && status.build !== 'dev'}<span class="build">{t('settings.sys.build', { build: status.build })}</span>{/if}{#if status?.update_available}<span class="badge ok">{t('settings.sys.updateAvailable')}</span>{/if}{#if status?.app_updates}<span class="badge">{t('settings.sys.appUpdates', { n: status.app_updates })}</span>{/if}</b>
            <span>{t('settings.sys.hint')}</span>
          </div>
          <div class="sc"><button onclick={() => wm.openSys('updates')}>{t('sys.updates')}</button><button onclick={() => wm.openSys('setup')}>{t('settings.sys.wizard')}</button></div>
        </div>
        <div class="srow">
          <div class="sl"><b>{t('sys.vault')}</b><span>{t('settings.vaultHint')}</span></div>
          <div class="sc"><button class="primary" onclick={() => wm.openSys('vault')}>{t('settings.vaultOpen')}</button></div>
        </div>
        <!-- the panel login: its screens are in "Agents" — this row switches there, on their tab -->
        <div class="srow login-devices">
          <div class="sl"><b>{t('settings.login')}</b><span>{t('settings.loginHint')}</span></div>
          <div class="sc"><button onclick={() => toAgentsSettings('login')}>{t('settings.loginOpen')}</button></div>
        </div>
        <div class="srow">
          <div class="sl"><b>{t('settings.reset')}</b><span>{t('settings.dev.stored')}</span></div>
          <div class="sc"><button class="danger" onclick={reset}>{t('settings.resetBtn')}</button></div>
        </div>
      </div>
    </section>
  </div>
</div>

<style>
  /* the page: the list of sections on the left, the sections one under another on the right */
  .settings { display: grid; grid-template-columns: 196px minmax(0, 1fr); gap: calc(28px * var(--sp)); align-items: start; }
  .snav { position: sticky; top: 0; display: flex; flex-direction: column; gap: 2px; min-width: 0; }
  .snav button { text-align: left; padding: calc(7px * var(--sp)) 12px; border: 1px solid transparent; border-radius: var(--r-sm); background: transparent; color: var(--muted); font-weight: 500; overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }
  .snav button:hover { background: var(--fill); color: var(--ink); border-color: transparent; }
  .snav button.on { background: var(--fill-2); color: var(--ink); }
  .saved { margin: 10px 12px 0; color: var(--muted); font-size: .76rem; font-variant-numeric: tabular-nums; min-height: 1.2em; }
  .scontent { display: flex; flex-direction: column; gap: calc(26px * var(--sp)); min-width: 0; max-width: 900px; }
  .scontent h2 { font-size: 1.15rem; }
  .ch { display: flex; align-items: baseline; flex-wrap: wrap; gap: 4px 12px; margin-bottom: calc(10px * var(--sp)); }
  .hint { margin: 0 0 calc(10px * var(--sp)); color: var(--muted); font-size: .87rem; line-height: 1.4; }
  .sl .hot { color: var(--bad); }
  .sl .warm { color: var(--warn); }
  .sl b .build { margin-left: 8px; color: var(--muted); font-weight: 400; font-size: .87rem; }
  .sl b .badge { margin-left: 8px; }
  .msg { overflow-wrap: anywhere; }

  /* ready-made themes: equal cards, three in a line — nine make a square */
  .thm { display: grid; grid-template-columns: repeat(3, minmax(0, 1fr)); gap: calc(10px * var(--sp)); }
  .thm-card { display: flex; flex-direction: column; align-items: stretch; gap: 5px; padding: 8px 8px 10px; text-align: left; background: var(--fill); border: 1px solid var(--line); border-radius: var(--r); min-width: 0; font-weight: 400; }
  .thm-card:hover { background: var(--fill-2); }
  .thm-card.active { border-color: var(--accent); box-shadow: 0 0 0 1px var(--accent) inset; background: var(--accent-soft); }
  .thm-prev { display: flex; align-items: flex-end; justify-content: flex-start; height: 64px; border-radius: calc(var(--r) - 6px); padding: 8px; margin-bottom: 3px; }
  .thm-panel { display: flex; flex-direction: column; gap: 4px; width: 68%; padding: 7px 8px; border: 1px solid; }
  .thm-dot { width: 10px; height: 10px; border-radius: 50%; }
  .thm-line { height: 3px; width: 90%; border-radius: 2px; }
  .thm-name { font-weight: 600; padding: 0 2px; overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }
  /* two lines of a hint in every card, so the cards are of one height; the whole hint is in the tooltip */
  .thm-hint { padding: 0 2px; color: var(--muted); font-size: .8rem; line-height: 1.35; min-height: 2.7em; display: -webkit-box; -webkit-box-orient: vertical; -webkit-line-clamp: 2; line-clamp: 2; overflow: hidden; }

  /* the colour schemes: cards of the same size as the themes, a preview drawn like the one in "Agents" (a side bar, lines of
     text, the accent) in the scheme's colours for the mode in use */
  .sch-card { display: flex; flex-direction: column; align-items: stretch; gap: 5px; padding: 8px 8px 10px; text-align: left; background: var(--fill); border: 1px solid var(--line); border-radius: var(--r); min-width: 0; font-weight: 400; }
  .sch-card:hover { background: var(--fill-2); }
  .sch-card.active { border-color: var(--accent); box-shadow: 0 0 0 1px var(--accent) inset; background: var(--accent-soft); }
  .sch-prev { position: relative; display: grid; grid-template-columns: 22px minmax(0, 1fr); gap: 8px; height: 64px; padding-right: 10px; margin-bottom: 3px; border-radius: calc(var(--r) - 6px); overflow: hidden; background: var(--pb); box-shadow: inset 0 0 0 1px color-mix(in oklab, var(--ink) 12%, transparent); }
  .sp-side { display: flex; flex-direction: column; align-items: center; gap: 7px; padding: 10px 0; background: var(--pp); }
  .sp-side i { width: 6px; height: 6px; border-radius: 2px; background: var(--pf); opacity: .5; }
  .sp-side i:first-child { background: var(--pa); opacity: 1; }
  .sp-main { display: grid; gap: 5px; align-content: start; padding-top: 10px; }
  .sp-main i { height: 4px; width: 82%; border-radius: 2px; background: var(--pf); opacity: .6; }
  .sp-main i:first-child { width: 55%; height: 5px; background: var(--pa); opacity: 1; }
  .sp-main i:last-child { width: 65%; }
  .sp-btn { position: absolute; right: 10px; bottom: 8px; width: 20px; height: 9px; border-radius: 3px; background: var(--pa); }
  .accs .sg { display: inline-flex; align-items: center; gap: 6px; }
  .adot { width: 11px; height: 11px; border-radius: 50%; flex: none; box-shadow: inset 0 0 0 1px rgb(0 0 0 / .14); }
  @media (pointer: coarse) { .accs .sg { min-height: 44px; } }   /* a finger's width on a phone and a foldable */

  .swatch { width: 26px; height: 26px; border-radius: 50%; border: 2px solid transparent; padding: 0; flex: none; }
  .swatch.active { border-color: var(--ink); box-shadow: 0 0 0 2px var(--bg); }
  .own { display: inline-flex; align-items: center; gap: 6px; color: var(--muted); font-size: .87rem; }
  /* the colour well as one more round swatch */
  .own input[type=color] { appearance: none; -webkit-appearance: none; width: 26px; height: 26px; padding: 0; border: 1px solid var(--line-2); border-radius: 50%; background: none; overflow: hidden; cursor: pointer; }
  .own input[type=color]::-webkit-color-swatch-wrapper { padding: 0; }
  .own input[type=color]::-webkit-color-swatch { border: 0; border-radius: 50%; }
  .own input[type=color]::-moz-color-swatch { border: 0; border-radius: 50%; }
  .bgs { display: grid; grid-template-columns: repeat(auto-fill, minmax(104px, 1fr)); gap: calc(8px * var(--sp)); }
  .bg { display: flex; flex-direction: column; gap: 5px; padding: 6px 6px 7px; font-size: .8rem; line-height: 1.25; min-width: 0; overflow-wrap: anywhere; font-weight: 400; text-align: left; background: var(--fill); border: 1px solid var(--line); border-radius: var(--r-sm); }
  .bg:hover { background: var(--fill-2); }
  .bg.active { border-color: var(--accent); box-shadow: 0 0 0 1px var(--accent) inset; }
  .bg-preview { display: block; height: 52px; border-radius: calc(var(--r-sm) - 3px); border: 1px solid var(--line); background-size: cover; }
  .bgurl { width: 100%; box-sizing: border-box; margin-top: calc(10px * var(--sp)); }
  .srow.lone { margin-top: calc(12px * var(--sp)); padding-top: calc(12px * var(--sp)); border-top: 1px solid var(--card-line); }
  .range { flex-wrap: nowrap; }
  .range input { width: min(240px, 44vw); }
  .range output { min-width: 3.2em; text-align: right; color: var(--muted); font-size: .87rem; font-variant-numeric: tabular-nums; }

  /* backups */
  .keep label { display: inline-flex; align-items: center; gap: 7px; color: var(--muted); font-size: .87rem; }
  .keep input { width: 4.6em; }
  .remote { width: min(26em, 100%); }
  .poolm { width: min(240px, 44vw); }
  .bktab { width: 100%; min-width: 470px; border-collapse: collapse; font-size: .88rem; font-variant-numeric: tabular-nums; }
  .bktab th, .bktab td { text-align: right; padding: 5px 0 5px 14px; white-space: nowrap; }
  .bktab th:first-child, .bktab td:first-child { text-align: left; padding-left: 0; white-space: normal; }
  .bktab th { color: var(--muted); font-size: .74rem; font-weight: 600; letter-spacing: .06em; text-transform: uppercase; border-bottom: 1px solid var(--card-line); }
  .bktab tbody tr + tr td { border-top: 1px solid color-mix(in oklab, var(--card-line) 55%, transparent); }
  .small { font-size: .8rem; }

  /* agent accounts: who · where from · what it holds · remove */
  .accs { display: grid; grid-template-columns: minmax(0, auto) auto minmax(0, 1fr) auto; align-items: center; gap: calc(8px * var(--sp)) 12px; }
  .acc { display: contents; }
  .acc b { min-width: 0; overflow-wrap: anywhere; }
  .acc .badge { justify-self: start; }
  .ad { color: var(--muted); font-size: .84rem; min-width: 0; overflow-wrap: anywhere; }
  .accs > .muted { grid-column: 1 / -1; }
  .accadd, .accimp { display: flex; flex-wrap: wrap; align-items: center; gap: calc(8px * var(--sp)); margin-top: calc(12px * var(--sp)); padding-top: calc(12px * var(--sp)); border-top: 1px solid var(--card-line); }
  .accadd input { flex: 1 1 7em; min-width: 0; }
  .accadd .key { flex: 2 1 10em; }

  /* devices: the certificate per system as a list of terms */
  .coder { gap: 6px 12px; }
  .coder a, .devs code { overflow-wrap: anywhere; }
  .os { display: grid; grid-template-columns: max-content minmax(0, 1fr); gap: calc(7px * var(--sp)) 16px; margin: calc(4px * var(--sp)) 0 0; font-size: .87rem; line-height: 1.45; }
  .os dt { font-weight: 600; }
  .os dd { margin: 0; color: var(--muted); min-width: 0; overflow-wrap: anywhere; }

  /* a narrow window: the list of sections lies across the top and stays there */
  @container win (max-width: 860px) {
    .settings { grid-template-columns: minmax(0, 1fr); gap: calc(14px * var(--sp)); }
    .snav { flex-direction: row; gap: 4px; top: calc(-1 * var(--bpt)); z-index: 2; margin: calc(-1 * var(--bpt)) calc(-1 * var(--bpx)) 0; padding: 8px var(--bpx); overflow-x: auto; scrollbar-width: none; background: var(--sticky-bg); backdrop-filter: var(--sticky-blur); -webkit-backdrop-filter: var(--sticky-blur); border-bottom: 1px solid var(--line); }
    .snav::-webkit-scrollbar { display: none; }
    .snav button { flex: none; overflow: visible; }
    .saved { display: none; }
    .scontent { max-width: none; }
  }
  @container win (max-width: 620px) {
    /* nine cards stay three by three: the hint gives way (it is in the tooltip), the name may take two lines */
    .thm-hint { display: none; }
    .thm-name { white-space: normal; overflow-wrap: anywhere; min-height: 2.5em; line-height: 1.25; }
    .thm-prev, .sch-prev { height: 52px; }
    .accs { grid-template-columns: minmax(0, 1fr); }
    .acc { display: grid; grid-template-columns: minmax(0, 1fr) auto auto; align-items: center; gap: 4px 10px; }
    .acc .ad { grid-column: 1 / -1; grid-row: 2; }
    .os { grid-template-columns: minmax(0, 1fr); gap: 2px; }
    .os dd { margin-bottom: calc(8px * var(--sp)); }
    .range input, .poolm { width: min(240px, 60vw); }
  }
</style>
