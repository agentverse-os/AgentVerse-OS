<script lang="ts">
  // "Settings → Sign-in and devices". The login off: the warning, two facts and "Turn sign-in on" — the enable ceremony on
  // this device (or, where passkeys do not work, why, and the commands on the server); "Sign-in is on" after it. The login
  // on: the devices (rename in place, "Disconnect" with a confirmation that names the device, "Sign out" for this one), "Add
  // a device" — a window (a sheet on a phone) with the one-time code, its countdown and the address —, "Remember the
  // sign-in", "Sign out on the other devices". A device that may not change the login (one without a passkey while a passkey
  // device exists) reads the list; what would change it is disabled, with the core's sentence under it. Every call goes
  // straight to the core (`auth` in api.ts): it must see this browser's session.
  import { onMount, onDestroy } from 'svelte';
  import { ui } from '../state.svelte';
  import { auth, api, HttpError, type AuthState, type AuthDevices, type AuthDevice, type AuthCode } from '../api';
  import { t, fmt } from '../i18n';
  import { toast } from '../toast.svelte';
  import Icon from '../Icon.svelte';
  import MsWindow from '../ui/MsWindow.svelte';
  import { passkeysHere, creationOptions, registrationJson, kindOf, thisDevice } from '../passkeys';
  import { forgetOwnerData } from '../ownerData';
  import '../mcpskills.css';

  const msg = (e: unknown) => (e instanceof Error ? e.message : String(e));
  /** The glyphs of the mock that the app's set has not (outlines, 24 × 24). */
  const G: Record<string, string> = {
    fp: '<path d="M6.2 9.2A6.6 6.6 0 0 1 12 5.6a6.5 6.5 0 0 1 6.5 6.5c0 2.6-.3 4.7-.9 6.4"/><path d="M4.9 13.2c.2 1.7.1 3.3-.5 4.9"/><path d="M8.6 12.3a3.4 3.4 0 0 1 6.8 0c0 3.2-.5 5.9-1.6 8"/><path d="M12 12.2c0 3.3-.7 6-2.2 8.3"/><path d="M8.5 15.6c-.2 1.6-.7 3-1.5 4.3"/><path d="M8.2 3.9A9.4 9.4 0 0 1 12 3.1c2 0 3.8.6 5.3 1.6"/>',
    phone: '<rect x="7" y="3" width="10" height="18" rx="2.2"/><path d="M11 18h2"/>',
    computer: '<rect x="5" y="5" width="14" height="10" rx="1.6"/><path d="M3 19h18"/>',
    tablet: '<rect x="4" y="5" width="16" height="14" rx="2"/><path d="M12 5v14"/>',
    check: '<path d="m5 12.5 4.5 4.5L19 7.5"/>',
    clock: '<circle cx="12" cy="12" r="8.5"/><path d="M12 7.5V12l3 2"/>',
    key: '<circle cx="8" cy="14" r="3.6"/><path d="m10.6 11.4 8-8M15.5 6.5l2.4 2.4"/>',
    server: '<rect x="4" y="4.5" width="16" height="6" rx="1.6"/><rect x="4" y="13.5" width="16" height="6" rx="1.6"/><path d="M7.5 7.5h.01M7.5 16.5h.01"/>',
    warn: '<path d="M12 4 21 19.5H3Z"/><path d="M12 10v4.5M12 17h.01"/>',
    script: '<path d="m4 17 6-6-6-6"/><path d="M12 19h8"/>',
  };
  const DEV_NAME = { phone: 'lgn.devPhone', tablet: 'lgn.devTablet', computer: 'lgn.devComputer' } as const;
  const REMEMBER: [number, string][] = [[30, 'lgn.days30'], [90, 'lgn.days90'], [0, 'lgn.forever']];

  let st = $state<AuthState | null>(null);
  let list = $state<AuthDevices | null>(null);
  let loading = $state(true);
  let loadErr = $state('');
  /** This is the separate address of "Agents" (no core behind `/api/auth` here): where the screens are. */
  let elsewhere = $state('');
  /** The panel's main address (passkeys work only there), for the link under "why". */
  let mainUrl = $state('');
  let busy = $state('');
  /** The line of the enable ceremony: a refusal, or the quiet one of a ceremony the owner cancelled. */
  let line = $state<{ text: string; tone: 'bad' | 'quiet' } | null>(null);
  /** The core's own sentence of a refused change (403): it stands under the controls. */
  let refused = $state('');
  let enabled = $state<{ name: string } | null>(null);
  let editing = $state<string | null>(null);
  let editName = $state('');
  type Win = { kind: 'add' } | { kind: 'disable'; dev: AuthDevice } | { kind: 'others' };
  let win = $state<Win | null>(null);
  let winErr = $state('');
  let code = $state<AuthCode | null>(null);
  let paired = $state('');
  let now = $state(Date.now());
  let clock: ReturnType<typeof setInterval> | undefined;
  let watch: ReturnType<typeof setInterval> | undefined;

  const mainOf = (host?: string | null) => (host ? `https://${host}/agents/?section=settings&tab=login` : '');
  async function load() {
    loading = true; loadErr = '';
    try {
      const s = await auth.state();
      // the separate address of "Agents" answers `/api/auth/state` with its own page, not the core's state
      if (!s || typeof s !== 'object' || typeof s.mode !== 'string') { await notHere(); return; }
      st = s;
      list = s.mode !== 'off' && s.logged_in ? await auth.devices() : null;
      if (s.mode === 'off' && s.passkeys?.reason === 'other_host') api.status().then((x) => { mainUrl = mainOf(x.edge_host); }).catch(() => {});
    } catch (e) {
      if (e instanceof HttpError && (e.status === 404 || e.status === 405)) { await notHere(); return; }
      loadErr = msg(e);
    } finally { loading = false; }
  }
  async function notHere() {
    try { elsewhere = mainOf((await api.status()).edge_host); } catch {}
    if (!elsewhere) loadErr = t('lgn.elsewhere');
  }
  onMount(() => { void load(); });
  onDestroy(stopClock);

  // ---- who may change the login (cloudd login_api.rs `manager`): a passkey device; a code device while there is none ----
  const me = $derived(list?.devices.find((d) => d.current) ?? null);
  const myKind = $derived(me?.kind ?? st?.device?.kind ?? null);
  const canChange = $derived(myKind === 'passkey' || (myKind === 'code' && !(list?.devices ?? []).some((d) => d.kind === 'passkey')));
  const changeNote = $derived(refused || (canChange ? '' : t('lgn.passkeyOnly')));
  function failed(e: unknown) { if (e instanceof HttpError && e.status === 403) refused = e.message; else toast(msg(e), 'bad'); }

  // ---- the login off: the enable ceremony ----
  const enableHere = $derived(!!st && passkeysHere() && st.passkeys?.available === true && st.can_enable === true);
  const whyNot = $derived(!st ? '' : !passkeysHere() ? t('lgn.whyBrowser') : st.passkeys?.available !== true ? (st.passkeys?.reason === 'ip_host' ? t('lgn.whyIp') : t('lgn.whyHost')) : t('lgn.cannotEnable'));
  function ceremonyLine(e: unknown): { text: string; tone: 'bad' | 'quiet' } {
    const name = (e as { name?: string })?.name;
    if (name === 'NotAllowedError' || name === 'AbortError') return { text: t('lgn.cancelled'), tone: 'quiet' };
    if (name === 'InvalidStateError') return { text: t('lgn.known'), tone: 'bad' };
    return { text: t('lgn.failed'), tone: 'bad' };
  }
  async function enable() {
    if (busy) return;
    busy = 'enable'; line = null;
    try {
      const b = await auth.enableBegin();
      let c: Credential | null = null;
      try { c = await navigator.credentials.create({ publicKey: creationOptions(b.options) }); } catch (e) { line = ceremonyLine(e); return; }
      if (!c) { line = { text: t('lgn.cancelled'), tone: 'quiet' }; return; }
      const r = await auth.enableFinish(t(DEV_NAME[thisDevice()]), registrationJson(c as PublicKeyCredential));
      enabled = { name: r.device?.name ?? '' };
      try { st = await auth.state(); list = await auth.devices(); } catch {}
    } catch (e) { line = { text: msg(e), tone: 'bad' }; }
    finally { busy = ''; }
  }
  const rememberDays = $derived(list?.settings.remember_days ?? 90);

  // ---- the devices ----
  const kindWord = (d: AuthDevice) => (d.kind === 'passkey' ? t('lgn.kindPasskey') : d.kind === 'code' ? t('lgn.kindCode') : t('lgn.kindScript'));
  const iconOf = (d: AuthDevice) => (d.kind === 'automation' ? 'script' : kindOf(d.user_agent || ''));
  const dayStart = (ms: number) => { const x = new Date(ms); x.setHours(0, 0, 0, 0); return x.getTime(); };
  function lastUse(d: AuthDevice): string {
    if (d.current) return t('lgn.now');
    const at = d.last_used_at ? Date.parse(d.last_used_at) : NaN;
    if (!Number.isFinite(at)) return t('lgn.never');
    const today = dayStart(now);
    if (at >= today) return t('lgn.today', { time: fmt.time(at) });
    if (at >= today - 86_400_000) return t('lgn.yesterday');
    return t('lgn.daysAgo', { n: Math.max(2, Math.round((today - dayStart(at)) / 86_400_000)) });
  }
  function focusIt(el: HTMLInputElement) { el.focus(); el.select(); }
  function startRename(d: AuthDevice) { if (!canChange || busy) return; editing = d.id; editName = d.name; }
  async function saveRename(d: AuthDevice) {
    if (editing !== d.id || busy) return;
    const name = editName.trim();
    if (!name || name === d.name) { editing = null; return; }
    busy = 'rename';
    try {
      const r = await auth.rename(d.id, name);
      if (list) list = { ...list, devices: list.devices.map((x) => (x.id === d.id ? { ...x, name: r.name } : x)) };
      toast(t('lgn.renamed', { name: r.name }));
    } catch (e) { failed(e); }
    finally { busy = ''; editing = null; }
  }
  async function disable(d: AuthDevice) {
    if (busy) return;
    busy = 'disable'; winErr = '';
    try { await auth.disable(d.id); win = null; toast(t('lgn.disabled', { name: d.name })); list = await auth.devices(); }
    catch (e) { if (e instanceof HttpError && e.status === 403) refused = e.message; winErr = msg(e); }
    finally { busy = ''; }
  }
  async function revokeOthers() {
    if (busy) return;
    busy = 'others'; winErr = '';
    try { const r = await auth.revokeOthers(); win = null; toast(t('lgn.othersDone', { n: r.ended })); list = await auth.devices(); }
    catch (e) { if (e instanceof HttpError && e.status === 403) refused = e.message; winErr = msg(e); }
    finally { busy = ''; }
  }
  async function setRemember(v: number) {
    if (busy || !canChange || !list) return;
    const was = list.settings.remember_days;
    busy = 'settings'; list = { ...list, settings: { remember_days: v } };
    try { const r = await auth.settings(v); list = { ...list, settings: r }; toast(t('lgn.saved', { what: `${t('lgn.remember')} — ${t(REMEMBER.find(([d]) => d === v)?.[1] ?? 'lgn.days90')}` })); }
    catch (e) { list = { ...list, settings: { remember_days: was } }; failed(e); }
    finally { busy = ''; }
  }
  async function logout() {
    if (busy) return;
    busy = 'logout';
    // what the app keeps of the owner's data on the device goes before the page leaves (ownerData.ts)
    try { await auth.logout(); const to = '/login?next=' + encodeURIComponent(location.pathname + location.search); await forgetOwnerData(); location.assign(to); }
    catch (e) { toast(msg(e), 'bad'); busy = ''; }
  }
  const signIn = () => location.assign('/login?next=' + encodeURIComponent(location.pathname + location.search));

  // ---- "Add a device": the code, its countdown from the core's expiry, the address; the list is read while the window is
  // open, so that the device that used the code is named
  const expiresAt = $derived(code?.expires_at ? Date.parse(code.expires_at) : NaN);
  const left = $derived(Number.isFinite(expiresAt) ? Math.max(0, expiresAt - now) : 0);
  const mmss = (ms: number) => { const s = Math.ceil(ms / 1000); return `${Math.floor(s / 60)}:${String(s % 60).padStart(2, '0')}`; };
  const pretty = (c: string) => (c.length === 8 ? `${c.slice(0, 4)} ${c.slice(4)}` : c);
  function stopClock() { if (clock) clearInterval(clock); if (watch) clearInterval(watch); clock = watch = undefined; }
  async function addDevice() {
    if (busy || !canChange) return;
    busy = 'code'; paired = ''; winErr = '';
    try {
      code = await auth.code(); win = { kind: 'add' };
      stopClock(); now = Date.now();
      const before = new Set((list?.devices ?? []).map((d) => d.id));
      clock = setInterval(() => { now = Date.now(); }, 1000);
      watch = setInterval(async () => {
        if (!code || paired || busy) return;
        try { const r = await auth.devices(); list = r; const fresh = r.devices.find((d) => !before.has(d.id)); if (fresh && !r.code) { paired = fresh.name; code = null; } } catch {}
      }, 4000);
    } catch (e) { failed(e); }
    finally { busy = ''; }
  }
  function closeAdd() { win = null; code = null; paired = ''; winErr = ''; stopClock(); now = Date.now(); }
  async function cancelCode() {
    if (busy) return;
    busy = 'cancel'; winErr = '';
    try { await auth.codeCancel(); toast(t('lgn.codeCancelled')); closeAdd(); list = await auth.devices(); }
    catch (e) { if (win) winErr = msg(e); else failed(e); }
    finally { busy = ''; }
  }
  async function copyUrl() { try { await navigator.clipboard.writeText(code?.url ?? ''); toast(t('lgn.copied'), 'info'); } catch (e) { toast(msg(e), 'bad'); } }
  const codeUntil = $derived(list?.code?.expires_at ? fmt.time(Date.parse(list.code.expires_at)) : '');

  const view = $derived(loading && !st && !elsewhere ? 'loading' : elsewhere ? 'elsewhere' : !st ? 'error' : enabled ? 'enabled' : st.mode === 'off' ? 'off' : list ? 'devices' : loadErr ? 'error' : 'signin');
</script>

{#snippet glyph(name: string)}<svg class="i lg-i" viewBox="0 0 24 24" aria-hidden="true">{@html G[name] ?? ''}</svg>{/snippet}

<div class="ms-page lg-page" data-lg={view}>
  {#if view === 'loading'}
    <p class="muted sm" role="status">{t('common.loading')}</p>
  {:else if view === 'elsewhere'}
    <div class="ms-card"><div class="in"><div class="ms-set"><div><b>{t('lgn.title')}</b><small>{t('lgn.elsewhere')}</small></div><button class="sm primary lg-elsewhere" onclick={() => location.assign(elsewhere)}>{t('lgn.elsewhereGo')}</button></div></div></div>
  {:else if view === 'error'}
    <h2 class="lg-h">{t('lgn.title')}</h2>
    <div class="lg-err" role="alert"><span>{loadErr}</span><button class="sm" disabled={loading} onclick={load}>{t('sx.retry')}</button></div>
  {:else if view === 'enabled' && enabled}
    <section class="lg-done">
      <div class="lg-okmark">{@render glyph('check')}</div>
      <h2>{t('lgn.enabledTitle')}</h2>
      <p class="lg-p">{t('lgn.enabledText', { name: enabled.name })}</p>
      <div class="lg-facts">
        <div>{@render glyph('clock')}<span>{rememberDays ? t('lgn.enabledDays', { n: rememberDays }) : t('lgn.enabledForever')}</span></div>
        <div>{@render glyph('server')}<span>{t('lgn.enabledLost')}</span></div>
      </div>
      <button class="primary lg-big-btn lg-open" onclick={() => { enabled = null; ui.section = 'work'; }}>{t('lgn.openAgents')}</button>
    </section>
  {:else if view === 'off' && st}
    <section class="lg-first">
      <h2 class="lg-h">{t('lgn.title')}</h2>
      <div class="lg-warn" role="note">{@render glyph('warn')}<span><b>{t('lgn.offTitle')}</b> {t('lgn.offText')}</span></div>
      {#if enableHere}
        <div class="lg-facts">
          <div>{@render glyph('key')}<span>{t('lgn.factFirst')}</span></div>
          <div>{@render glyph(thisDevice())}<span>{t('lgn.factOthers')}</span></div>
        </div>
        {#if line}<p class="lg-line {line.tone}" role="status">{line.text}</p>{/if}
        <button class="primary lg-big-btn lg-enable" disabled={!!busy} onclick={enable}>{@render glyph('fp')}<span>{t('lgn.enable')}</span></button>
      {:else}
        <p class="lg-why" role="note">{whyNot}{#if mainUrl && st.passkeys?.reason === 'other_host'}{' '}<a class="lg-main" href={mainUrl}>{t('lgn.openMain')}</a>{/if}</p>
        <div class="lg-server">
          <p>{t('lgn.serverWay')}</p>
          <code class="lg-cmd">sudo cloudd login add-device</code>
          <p>{t('lgn.serverOn')}</p>
          <code class="lg-cmd">sudo cloudd login on</code>
        </div>
      {/if}
    </section>
  {:else if view === 'signin'}
    <div class="ms-card"><div class="in"><div class="ms-set"><div><b>{t('lgn.title')}</b><small>{t('lgn.signIn')}</small></div><button class="sm primary lg-signin" onclick={signIn}>{t('lgn.signInGo')}</button></div></div></div>
  {:else if view === 'devices' && list}
    <div class="lg-hd"><h2 class="lg-h">{t('lgn.title')}</h2><button class="sm primary lg-add lg-add-top" disabled={!canChange || !!busy} onclick={addDevice}>{t('lgn.add')}</button></div>
    <section class="lg-g">
      <div class="lg-sec">{t('lgn.devices')}</div>
      <div class="ms-card ms-rows lg-list">
        {#each list.devices as d (d.id)}
          <div class="lg-dev" data-device={d.id} class:current={d.current}>
            <span class="lg-ico">{@render glyph(iconOf(d))}</span>
            <div class="lg-mid">
              {#if editing === d.id}
                <input class="sm lg-rename" aria-label={t('lgn.nameLabel')} maxlength="64" bind:value={editName} use:focusIt onkeydown={(e) => { if (e.key === 'Enter') { e.preventDefault(); void saveRename(d); } else if (e.key === 'Escape') { e.preventDefault(); editing = null; } }} onblur={() => saveRename(d)} />
              {:else}
                <div class="lg-n">
                  <button class="lg-name" disabled={!canChange || !!busy} title={t('lgn.rename', { name: d.name })} aria-label={t('lgn.rename', { name: d.name })} onclick={() => startRename(d)}><span>{d.name}</span>{#if canChange}<Icon name="edit" size="s" />{/if}</button>
                  {#if d.current}<span class="chip accent">{t('lgn.thisDevice')}</span>{/if}
                  {#if d.kind === 'code'}<span class="chip warn">{t('lgn.noKey')}</span>{/if}
                </div>
              {/if}
              <div class="lg-m">{kindWord(d)} · <span class:lg-now={d.current}>{lastUse(d)}</span></div>
            </div>
            {#if d.current}<button class="sm lg-logout" disabled={!!busy} onclick={logout}>{t('lgn.logout')}</button>
            {:else}<button class="sm lg-disable" disabled={!canChange || !!busy} onclick={() => { winErr = ''; win = { kind: 'disable', dev: d }; }}>{t('lgn.disable')}</button>{/if}
          </div>
        {/each}
      </div>
      {#if list.code && codeUntil && win?.kind !== 'add'}<p class="lg-hint lg-code-active">{t('lgn.codeActive', { time: codeUntil })}{#if canChange}{' '}<button class="link lg-cancel-code" disabled={!!busy} onclick={cancelCode}>{t('lgn.cancelCode')}</button>{/if}</p>{/if}
      {#if changeNote}<p class="lg-note" role="note">{changeNote}</p>{/if}
      <button class="lg-add lg-add-bottom" disabled={!canChange || !!busy} onclick={addDevice}>{t('lgn.add')}</button>
    </section>
    <section class="lg-g">
      <div class="lg-sec">{t('lgn.session')}</div>
      <div class="lg-two">
        <div class="ms-card lg-list"><div class="lg-set">
          <div><span>{t('lgn.remember')}</span><small>{t('lgn.rememberHint')}</small></div>
          <select class="sm lg-remember" aria-label={t('lgn.remember')} value={String(list.settings.remember_days)} disabled={!canChange || !!busy} onchange={(e) => setRemember(Number(e.currentTarget.value))}>
            {#each REMEMBER as [n, k] (n)}<option value={String(n)}>{t(k)}</option>{/each}
          </select>
        </div></div>
      </div>
      {#if changeNote}<p class="lg-note" role="note">{changeNote}</p>{/if}
      <button class="lg-others" disabled={!canChange || !!busy} onclick={() => { winErr = ''; win = { kind: 'others' }; }}>{t('lgn.others')}</button>
    </section>
  {/if}
</div>

{#if win?.kind === 'add'}
  <MsWindow label={t('lgn.addTitle')} cls="narrow lg-add-win" onclose={closeAdd}>
    <div class="ms-dh"><h2>{t('lgn.addTitle')}</h2><span class="sp"></span><button class="icon ghost lg-x" aria-label={t('lgn.close')} onclick={closeAdd}><Icon name="x" /></button></div>
    <div class="ms-db">
      {#if paired}
        <p class="lg-paired" role="status">{@render glyph('check')}<span>{t('lgn.paired', { name: paired })}</span></p>
      {:else if code}
        <div class="lg-code mono" data-code={code.code}>{pretty(code.code)}</div>
        <!-- the code makes a passkey device only, unless the installation cannot do passkeys -->
        <p class="lg-hint lg-add-how">{t(code.without_key ? 'lgn.addTextNoKey' : 'lgn.addText')}</p>
        <div class="lg-url"><span class="lg-url-l">{t('lgn.address')}</span><code class="mono">{code.url}</code><button class="sm lg-copy" onclick={copyUrl}><Icon name="copy" size="s" /> {t('lgn.copy')}</button></div>
        <p class="lg-hint lg-add-only">{t('lgn.addOnly')}</p>
        {#if left > 0}<p class="lg-left" role="timer">{t('lgn.left', { time: mmss(left) })}</p>{:else}<p class="lg-left gone" role="status">{t('lgn.expired')}</p>{/if}
      {/if}
      {#if winErr}<p class="lg-werr" role="alert">{winErr}</p>{/if}
    </div>
    <footer class="ms-df">
      {#if !paired && code}
        {#if left > 0}<button class="ghost lg-cancel-code" disabled={!!busy} onclick={cancelCode}>{t('lgn.cancelCode')}</button>{:else}<button class="lg-new-code" disabled={!!busy} onclick={addDevice}>{t('lgn.newCode')}</button>{/if}
      {/if}
      <span class="sp"></span><button class="primary lg-done-btn" onclick={closeAdd}>{t('lgn.done')}</button>
    </footer>
  </MsWindow>
{:else if win?.kind === 'disable'}
  {@const d = win.dev}
  <MsWindow label={t('lgn.disableQ', { name: d.name })} cls="small lg-disable-win" onclose={() => (win = null)}>
    <div class="ms-db"><h2>{t('lgn.disableQ', { name: d.name })}</h2><p class="muted">{t('lgn.disableText')}</p>{#if winErr}<p class="lg-werr" role="alert">{winErr}</p>{/if}</div>
    <footer class="ms-df"><span class="sp"></span><button onclick={() => (win = null)}>{t('lgn.cancel')}</button><button class="danger lg-disable-yes" disabled={!!busy} onclick={() => disable(d)}>{t('lgn.disable')}</button></footer>
  </MsWindow>
{:else if win?.kind === 'others'}
  <MsWindow label={t('lgn.othersQ')} cls="small lg-others-win" onclose={() => (win = null)}>
    <div class="ms-db"><h2>{t('lgn.othersQ')}</h2><p class="muted">{t('lgn.othersText')}</p>{#if winErr}<p class="lg-werr" role="alert">{winErr}</p>{/if}</div>
    <footer class="ms-df"><span class="sp"></span><button onclick={() => (win = null)}>{t('lgn.cancel')}</button><button class="danger lg-others-yes" disabled={!!busy} onclick={revokeOthers}>{t('lgn.othersOk')}</button></footer>
  </MsWindow>
{/if}

<style>
  /* The mock's language in the app's tokens: a warning box, a card of facts, rows of devices in one card separated by
     hairlines, chips, a big monospaced code; one column of 720 px at most. Foreign text — a device's name, an address, the
     core's words — wraps anywhere and never widens the page. */
  .lg-page { max-width: 720px; gap: 18px; }
  .lg-h { font-size: 18px; font-weight: 650; margin: 0; min-width: 0; overflow-wrap: anywhere; }
  .lg-hd { display: flex; align-items: center; justify-content: space-between; gap: 8px 12px; flex-wrap: wrap; min-width: 0; }
  .lg-g { display: grid; gap: 10px; min-width: 0; }
  .lg-sec { display: none; font-size: 11.5px; font-weight: 600; letter-spacing: .06em; text-transform: uppercase; color: var(--fg-3); margin: 2px 2px 0; }
  .lg-i { width: 20px; height: 20px; stroke-width: 1.7; }

  /* the login off */
  .lg-first, .lg-done { display: grid; gap: 14px; min-width: 0; max-width: 520px; }
  .lg-warn { display: flex; gap: 10px; align-items: flex-start; padding: 10px 12px; border-radius: var(--r-2); background: var(--warn-soft); color: var(--fg-1); font-size: 13px; line-height: 1.45; min-width: 0; }
  .lg-warn :global(svg) { color: var(--warn); margin-top: 1px; }
  .lg-warn b { color: var(--warn-text); }
  .lg-warn span { min-width: 0; overflow-wrap: anywhere; }
  .lg-facts { display: grid; gap: 10px; padding: 14px; border-radius: var(--r-3); background: var(--bg-2); border: 1px solid var(--line-1); font-size: 13px; color: var(--fg-2); min-width: 0; }
  .lg-facts > div { display: flex; gap: 10px; align-items: flex-start; min-width: 0; }
  .lg-facts > div > span { min-width: 0; overflow-wrap: anywhere; }
  .lg-facts :global(svg) { width: 17px; height: 17px; margin-top: 1px; color: var(--fg-3); }
  button.lg-big-btn { width: 100%; height: auto; min-height: 48px; border-radius: 12px; font-size: 14.5px; gap: 8px; white-space: normal; }
  .lg-line { margin: 0; font-size: 13px; line-height: 1.45; overflow-wrap: anywhere; }
  .lg-line.bad { padding: 10px 12px; border-radius: var(--r-2); background: var(--bad-soft); }
  .lg-line.quiet { color: var(--fg-3); }
  .lg-why { margin: 0; font-size: 13px; line-height: 1.45; color: var(--fg-1); overflow-wrap: anywhere; }
  .lg-server { display: grid; gap: 6px; font-size: 12.5px; color: var(--fg-2); min-width: 0; }
  .lg-server p { margin: 0; overflow-wrap: anywhere; }
  .lg-cmd { display: block; padding: 8px 12px; border-radius: var(--r-2); background: var(--bg-3); border: 1px solid var(--line-1); color: var(--fg-1); overflow-wrap: anywhere; user-select: all; }

  /* "Sign-in is on" */
  .lg-done { justify-items: center; text-align: center; margin: 8px auto 0; }
  .lg-done h2 { font-size: 22px; font-weight: 600; margin: 0; }
  .lg-done .lg-facts { justify-self: stretch; text-align: left; }
  .lg-okmark { width: 60px; height: 60px; border-radius: 50%; background: var(--ok-soft); color: var(--ok); display: grid; place-items: center; }
  .lg-okmark :global(svg) { width: 30px; height: 30px; stroke-width: 2.2; }
  .lg-p { margin: 0; color: var(--fg-2); overflow-wrap: anywhere; }

  /* the devices */
  .lg-dev { display: flex; align-items: center; gap: 12px; padding: 10px 12px; min-width: 0; }
  .lg-ico { width: 34px; height: 34px; border-radius: 9px; background: var(--bg-3); display: grid; place-items: center; color: var(--fg-2); flex: none; }
  .lg-mid { flex: 1 1 auto; min-width: 0; display: grid; gap: 1px; }
  .lg-n { display: flex; align-items: center; gap: 4px 6px; flex-wrap: wrap; min-width: 0; }
  button.lg-name { height: auto; min-height: 24px; padding: 0; gap: 5px; border: 0; background: none; color: var(--fg-1); font-weight: 600; font-size: 13.5px; text-align: left; white-space: normal; justify-content: flex-start; min-width: 0; max-width: 100%; }
  button.lg-name > span { min-width: 0; overflow-wrap: anywhere; }
  button.lg-name :global(svg) { color: var(--fg-3); opacity: .7; }
  button.lg-name:hover:not(:disabled) > span { text-decoration: underline dotted; }
  button.lg-name:disabled { opacity: 1; cursor: default; }
  button.lg-name:active { transform: none; }
  .lg-rename { width: 100%; max-width: 320px; }
  .lg-m { font-size: 12px; color: var(--fg-3); min-width: 0; overflow-wrap: anywhere; }
  .lg-now { color: var(--ok); }
  .lg-dev > button { flex: none; }
  .lg-hint { margin: 0; font-size: 12.5px; color: var(--fg-3); line-height: 1.45; overflow-wrap: anywhere; }
  .lg-hint button.link { color: var(--accent); text-decoration: none; font-weight: 500; }
  .lg-note { margin: 0; font-size: 12.5px; color: var(--fg-2); line-height: 1.45; overflow-wrap: anywhere; }
  button.lg-add-bottom { display: none; }
  .lg-two { display: flex; gap: 12px; flex-wrap: wrap; min-width: 0; }
  .lg-two > .lg-list { flex: 1 1 260px; max-width: 460px; min-width: 0; }
  .lg-set { display: flex; align-items: center; justify-content: space-between; gap: 8px 12px; padding: 12px; font-size: 13.5px; flex-wrap: wrap; min-width: 0; }
  .lg-set > div { min-width: 0; flex: 1 1 160px; }
  .lg-set small { display: block; font-size: 12px; color: var(--fg-3); }
  button.lg-others { justify-self: start; height: auto; min-height: 28px; padding: 2px 0; border: 0; background: none; color: var(--bad); font-weight: 500; white-space: normal; text-align: left; }
  button.lg-others:hover:not(:disabled) { text-decoration: underline; }
  .lg-err { display: flex; align-items: center; gap: 10px; flex-wrap: wrap; color: var(--bad); font-size: 13px; }
  .lg-err > span { flex: 1 1 180px; overflow-wrap: anywhere; min-width: 0; }

  /* the window of a new device */
  .lg-code { font-size: 26px; font-weight: 500; line-height: 1.1; letter-spacing: .06em; color: var(--fg-1); }
  .lg-url { display: flex; align-items: center; gap: 6px 10px; flex-wrap: wrap; min-width: 0; padding: 8px 10px; border-radius: var(--r-2); background: var(--bg-3); border: 1px solid var(--line-1); }
  .lg-url-l { font-size: 11.5px; color: var(--fg-3); flex: 1 0 100%; }
  .lg-url code { flex: 1 1 160px; min-width: 0; overflow-wrap: anywhere; color: var(--fg-1); }
  .lg-left { margin: 0; font-size: 12.5px; color: var(--warn-text); font-variant-numeric: tabular-nums; }
  .lg-left.gone { color: var(--bad); }
  .lg-paired { display: flex; align-items: center; gap: 8px; margin: 0; color: var(--ok); font-weight: 600; overflow-wrap: anywhere; min-width: 0; }
  .lg-paired > span { min-width: 0; }
  .lg-werr { margin: 0; color: var(--bad); font-size: 12.5px; overflow-wrap: anywhere; }

  /* a phone: the sections are named, "Add a device" is a wide button under the list, the red link in the middle */
  @container ms (max-width: 560px) {
    .lg-sec { display: block; }
    button.lg-add-top { display: none; }
    button.lg-add-bottom { display: flex; width: 100%; min-height: 42px; background: transparent; }
    button.lg-others { justify-self: center; text-align: center; }
    .lg-two > .lg-list { max-width: none; }
    .lg-h { font-size: 16px; }
  }
  @media (pointer: coarse) { button.lg-others, button.lg-name { min-height: 44px; } }
</style>
