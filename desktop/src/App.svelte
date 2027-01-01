<script lang="ts">
  import Toasts from './lib/Toasts.svelte';
  import Offline from './lib/Offline.svelte';
  import Screensaver from './lib/Screensaver.svelte';
  import { bootDone, bootMessage, bootActive } from './lib/boot';
  // The AgentVerse OS shell (3.12): a desktop with wallpaper and icons, windows on top, a taskbar with a start
  // menu.
  import Windows from './lib/Windows.svelte';
  import Agents from './lib/Agents.svelte';
  import Taskbar from './lib/Taskbar.svelte';
  import StartMenu from './lib/StartMenu.svelte';
  import DesktopIcons from './lib/DesktopIcons.svelte';
  import Widgets from './lib/Widgets.svelte';
  import { widgets } from './lib/widgets.svelte';
  import MobileShell from './lib/MobileShell.svelte';
  import { device } from './lib/device.svelte';
  import { wm, type SysApp } from './lib/windows.svelte';
  import { watchLaunches } from './lib/mode';
  import { api, type SystemStatus } from './lib/api';
  import { apply, load, loadRemote, watchSystem, saveLocal, saveRemote, syncLink, type Appearance } from './lib/theme';
  import { LINK_KEY } from './lib/schemes';
  import { t, tn } from './lib/i18n.svelte';

  let status = $state<SystemStatus | null>(null);
  let ctx = $state<{ x: number; y: number } | null>(null);
  // Does the browser trust the AgentVerse OS certificate: the Service Worker is registered only with a fully trusted certificate, an
  // "exception" does not count. Without trust the webviews in code-server (extension panels, incl. Claude Code), the PWA and apps on other
  // ports do not work.
  let certWarn = $state(false);
  $effect(() => {
    if (!('serviceWorker' in navigator) || localStorage.getItem('cloudos.certwarn.until') && Number(localStorage.getItem('cloudos.certwarn.until')) > Date.now()) return;
    navigator.serviceWorker.register('/sw.js', { scope: '/' }).catch((e: unknown) => { const m = String(e); if (m.includes('SSL') || m.includes('certificate') || m.includes('SecurityError')) certWarn = true; });
  });
  function dismissCert() { certWarn = false; localStorage.setItem('cloudos.certwarn.until', String(Date.now() + 7 * 86400_000)); }
  // connection with the core: the first answer removes the loading screen; no answer for longer than 25 s — the "no
  // connection" overlay, an answer removes it. The threshold is by time, not by the number of misses: one poll with
  // retries may take longer than the interval (especially in WebKit).
  let failures = $state(0);
  let offlineSince = $state(0);
  let lastOk = Date.now();
  let polling = false;
  async function poll() {
    if (polling) return;
    polling = true;
    try {
      status = await api.status();
      failures = 0; offlineSince = 0; lastOk = Date.now(); bootDone();
    } catch (e) {
      status = null; failures += 1;
      if (bootActive()) bootMessage(failures < 2 ? t('boot.retry') : t('boot.down', { n: failures }), failures >= 2);
    } finally { polling = false; }
  }
  $effect(() => {
    poll();
    const t = setInterval(poll, 10000);
    const w = setInterval(() => { if (!bootActive() && !offlineSince && Date.now() - lastOk > 25000) offlineSince = lastOk; }, 1000);
    return () => { clearInterval(t); clearInterval(w); };
  });
  const saverStatus = $derived(status ? t('saver.ok', { windows: tn('saver.windows', wm.wins.length) }) : t('common.noCore'));

  // appearance: right away from localStorage, then from the core (shared across all devices); changes from the taskbar
  // are saved
  const initial = load();
  let appearance = $state<Appearance>(initial);
  apply(initial);
  let remoteLoaded = false;
  $effect(() => { loadRemote().then(r => { if (r) appearance = r; remoteLoaded = true; }); });
  let lastLook = '';
  $effect(() => {
    const a = $state.snapshot(appearance);
    // the scheme and the mode shared with "Agents": a later choice in the record is taken, a later one of ours is
    // written there; the effect runs again with what was taken
    const linked = syncLink(a);
    if (linked) { appearance = linked; return; }
    const look = [a.mode, a.look, a.surface, a.background, a.contrast].join('|');
    const fade = !!lastLook && look !== lastLook && !a.reduceMotion && typeof document.startViewTransition === 'function' && !matchMedia('(prefers-reduced-motion: reduce)').matches;
    lastLook = look;
    if (fade) document.startViewTransition(() => apply(a)); else apply(a);
    saveLocal(a); if (remoteLoaded) saveRemote(a);
  });
  $effect(() => watchSystem(() => appearance));
  // a choice made in "Agents" or in another tab while this one is open
  $effect(() => {
    const on = (e: StorageEvent) => { if (e.key !== LINK_KEY && e.key !== null) return; const s = syncLink($state.snapshot(appearance)); if (s) appearance = s; };
    addEventListener('storage', on); return () => removeEventListener('storage', on);
  });

  // deep links: /#projects, /#store, /#system, /#settings, /#app=<name> open a window
  const sysApps: SysApp[] = ['projects', 'agents', 'store', 'system', 'settings', 'files', 'vault', 'setup', 'updates'];
  // a separate web app without the shell: /?app=agents — one system window full screen (installed on the phone with its own
  // icon)
  const standalone = new URLSearchParams(location.search).get('app');
  $effect(() => { if (standalone === 'agents') document.title = `${t('sys.agents')} · AgentVerse OS`; });
  function openFromHash() {
    const h = location.hash.slice(1);
    if (!h) return;
    if (sysApps.includes(h as SysApp)) wm.openSys(h as SysApp);
    else if (h.startsWith('app=')) wm.openSys('appdetail', { name: h.slice(4) }, h.slice(4));
    else if (h.startsWith('ready=')) wm.openSys('appready', { name: h.slice(6) });
    history.replaceState(null, '', location.pathname);
  }
  $effect(() => { openFromHash(); window.addEventListener('hashchange', openFromHash); return () => window.removeEventListener('hashchange', openFromHash); });
  // One app, two modes: a shortcut into "Agents" (a new conversation, the inbox, the chat) used while the Desktop is shown
  // opens that place; the plain start of the app (only the launch mark in the address) leaves the Desktop as it is. The
  // remembered mode is not touched either way.
  watchLaunches((u) => { if (u.pathname.startsWith('/agents/') && [...u.searchParams.keys()].some(k => k !== 'src')) location.assign(u.href); });
  // the first visit from this browser: while the first-run wizard is not done (the core, kv setup.done) — open it on any device;
  // otherwise on desktop — Projects (the phone starts from the home screen). The decision is made on the core's first answer.
  const firstVisit = !location.hash && !localStorage.getItem('cloudos.firstrun');
  let firstOpened = false;
  $effect(() => {
    if (!firstVisit || firstOpened || !status) return;
    firstOpened = true; localStorage.setItem('cloudos.firstrun', '1');
    if (status.setup_done === false) wm.openSys('setup');
    else if (!device.phone && !wm.wins.length) wm.openSys('projects');
  });

  // keyboard: Alt+Tab — the next window, Esc — close the menu, Meta/Ctrl+Space — the start menu, Alt+F4/Ctrl+W are left alone
  // (the browser)
  function keys(e: KeyboardEvent) {
    if (e.key === 'Tab' && e.altKey) { e.preventDefault(); wm.cycle(); }
    else if (e.key === 'Escape') { wm.startOpen = false; ctx = null; widgets.picker = false; }
    else if (e.key === ' ' && (e.metaKey || e.ctrlKey)) { e.preventDefault(); wm.startOpen = !wm.startOpen; }
  }
</script>

<svelte:window onkeydown={keys} />
{#if offlineSince && !bootActive()}<Offline since={offlineSince} attempts={failures} onretry={poll} />{/if}
<Screensaver minutes={appearance.screensaver ?? 10} statusText={saverStatus} look={appearance.look ?? 'default'} />
{#if standalone === 'agents'}
  <div class="standalone" role="application" aria-label="AgentVerse OS · {t('sys.agents')}">
    <Agents />
    <Toasts />
  </div>
{:else if device.phone}
  <div class="desktop" role="application" aria-label="AgentVerse OS">
    {#if certWarn && !wm.wins.some(w => !w.minimized)}<div class="certwarn phone"><span>{t('cert.phone')} <a href="/api/ca.crt">{t('cert.download')}</a> · <button class="link" onclick={() => wm.openSys('settings')}>{t('cert.how')}</button></span><button class="x" title={t('cert.hide')} onclick={dismissCert}>✕</button></div>{/if}
    <MobileShell bind:appearance {status} />
    <Windows bind:appearance />
    <Toasts />
  </div>
{:else}
<div class="desktop" role="application" aria-label="AgentVerse OS" oncontextmenu={(e) => { if ((e.target as HTMLElement).closest('.win, .taskbar, .dock, .menu, .widget, input, textarea, a')) return; e.preventDefault(); ctx = { x: e.clientX, y: e.clientY }; }} onclick={() => ctx = null}>
  {#if certWarn}<div class="certwarn"><span>{t('cert.desktop')} <a href="/api/ca.crt">{t('cert.download')}</a> · <button class="link" onclick={() => wm.openSys('settings')}>{t('cert.howLong')}</button></span><button class="x" title={t('cert.hide')} onclick={dismissCert}>✕</button></div>{/if}
  <DesktopIcons look={appearance.look ?? 'default'} />
  <Widgets />
  <Windows bind:appearance />
  <Toasts />
  {#if ctx}
    <ul class="ctx" role="menu" style="left:{Math.min(ctx.x, innerWidth - 240)}px; top:{Math.min(ctx.y, innerHeight - 200)}px">
      <li role="menuitem"><button class="plain" onclick={() => { widgets.picker = true; ctx = null; }}>{t('ctx.addWidget')}</button></li>
      <li role="menuitem"><button class="plain" onclick={() => { wm.openSys('settings'); ctx = null; }}>{t('ctx.appearance')}</button></li>
      <li role="menuitem"><button class="plain" onclick={() => { wm.closeAll(); ctx = null; }}>{t('ctx.closeAll')}</button></li>
      <li role="menuitem"><button class="plain" onclick={() => { location.reload(); }}>{t('ctx.reload')}</button></li>
    </ul>
  {/if}
  <StartMenu />
  <Taskbar bind:appearance {status} />
</div>
{/if}

<style>
  .standalone { position: fixed; inset: 0; padding: 0; box-sizing: border-box; display: flex; background: #0b0d12; container: win / inline-size; }
  .standalone > :global(.agents) { flex: 1; min-height: 0; }
  .certwarn { position: fixed; bottom: calc(var(--shell-b) + 10px); left: 50%; transform: translateX(-50%); z-index: 1900; width: max-content; max-width: min(92vw, 860px); display: flex; gap: 10px; align-items: center; padding: 8px 12px; border-radius: var(--r-sm, 8px); background: color-mix(in srgb, var(--bad, #c33) 18%, var(--panel, #222)); border: 1px solid var(--bad, #c33); color: var(--ink, #eee); font-size: .9rem; line-height: 1.35; box-shadow: var(--shadow-2); }
  .certwarn.phone { bottom: calc(var(--m-nav-b) + env(safe-area-inset-bottom, 0px) + 10px); z-index: 2100; width: auto; left: 10px; right: calc(10px + var(--m-nav-r)); transform: none; }
  .certwarn a { color: inherit; text-decoration: underline; }
  .certwarn .link { background: none; border: 0; padding: 0; color: inherit; text-decoration: underline; cursor: pointer; font: inherit; border-radius: 0; box-shadow: none; }
  .certwarn .x { background: none; border: 0; color: inherit; cursor: pointer; font-size: 1rem; padding: 0 4px; box-shadow: none; }

  .desktop { position: fixed; inset: 0; overflow: hidden; }
  .ctx { position: fixed; z-index: 3000; list-style: none; margin: 0; padding: 5px; background: var(--pop-bg); backdrop-filter: var(--pop-blur); -webkit-backdrop-filter: var(--pop-blur); border: 1px solid var(--line-2); border-radius: var(--pop-r); box-shadow: var(--pop-shadow); min-width: 220px; transition: opacity .14s var(--ease), transform .14s var(--ease); transform-origin: top left; }
  @starting-style { .ctx { opacity: 0; transform: scale(.96); } }
  .ctx button { width: 100%; text-align: left; background: transparent; border-color: transparent; padding: 8px 12px; border-radius: max(var(--r-xs), calc(var(--pop-r) - 5px)); box-shadow: none; font-weight: 400; }
  .ctx button:hover { background: var(--fill-2); border-color: transparent; }
</style>
