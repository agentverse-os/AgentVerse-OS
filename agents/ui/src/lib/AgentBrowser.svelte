<!-- Agent browser: a screencast of the headless Chromium tab from the workspace and input into it. The same tab the
     agent uses through Playwright MCP. Lives in the sidebar. -->
<script lang="ts">
  import { onDestroy, tick } from 'svelte';
  import { api, type BrowserStatus, type BrowserTab } from './api';
  import { data, ui, msg } from './state.svelte';
  import { toast } from './toast.svelte';
  import { t } from './i18n';
  import Icon from './Icon.svelte';
  import { isMove, keyMessage, PAD, typedSince } from './browserKeys';
  let { project }: { project: string } = $props();
  let status = $state<BrowserStatus | null>(null);
  let busy = $state(false);
  let error = $state('');
  let tabs = $state<BrowserTab[]>([]);
  let active = $state('');
  let url = $state('');
  let addr = $state('');
  let addrFocused = false;
  let frame = $state('');
  let frameW = $state(0); let frameH = $state(0);
  let frames = $state(0);
  let ws: WebSocket | null = null;
  let img = $state<HTMLImageElement | null>(null);
  let view = $state<HTMLDivElement | null>(null);
  let connected = $state(false);
  let reconnectT: ReturnType<typeof setTimeout> | null = null;
  let ro: ResizeObserver | null = null;
  let lastVp = { w: 0, h: 0 };
  const send = (m: Record<string, unknown>) => { if (ws?.readyState === WebSocket.OPEN) ws.send(JSON.stringify(m)); };
  // Design Mode: highlight under the cursor, a click puts the element (HTML, styles, crop) into the composer of the
  // selected conversation
  let design = $state(false);
  let hoverT = 0;
  let picking = $state(false);
  function setDesign(on: boolean) { design = on; send({ kind: 'design', on }); }
  function onElement(m: any) {
    picking = false;
    if (m.error) { toast(t('design.error', { error: m.error }), 'bad'); return; }
    const styles = Object.entries(m.styles ?? {}).map(([k, v]) => `${k}: ${v}`).join('; ');
    const sizeLine = m.rect ? `${Math.round(m.rect.w)}×${Math.round(m.rect.h)} px` : '';
    const text = `${t('design.element', { url: m.url ?? url, selector: m.selector ?? m.tag ?? '?' })}${sizeLine ? ` · ${sizeLine}` : ''}\n\`\`\`html\n${(m.html ?? '').trim()}\n\`\`\`\n${styles ? `${t('design.styles')}: ${styles}\n` : ''}`;
    const detail: { text: string; image?: { name: string; type: string; data: string }; handled: boolean } = { text, handled: false };
    if (m.png) detail.image = { name: `element-${Date.now()}.png`, type: 'image/png', data: m.png };
    window.dispatchEvent(new CustomEvent('agents:design', { detail }));
    if (detail.handled) toast(t('design.picked', { selector: m.selector ?? m.tag ?? '' })); else toast(t('design.noComposer'), 'bad');
  }

  async function refresh() { try { status = await api.browserStatus(project); error = ''; } catch (e) { error = msg(e); } }
  async function enable() {
    if (busy) return; busy = true;
    try { status = await api.browserSet(project, true); await data.setBrowser(project, { agent: true }); connect(); }
    catch (e) { error = msg(e); toast(msg(e), 'bad'); } finally { busy = false; }
  }
  async function disable() {
    if (busy) return; busy = true;
    try { close(); await api.browserSet(project, false).catch(() => {}); await data.setBrowser(project, { agent: false }); toast(t('abrowser.disabledToast', { project })); }
    catch (e) { toast(msg(e), 'bad'); } finally { busy = false; }
  }
  async function install() {
    if (busy) return; busy = true;
    try { const p = await api.browserInstall(project); toast(t('abrowser.installing')); ui.open({ project, kind: 'pty', id: p.id }); }
    catch (e) { toast(msg(e), 'bad'); } finally { busy = false; }
  }
  function connect(target = '') {
    close();
    let sock: WebSocket; try { sock = new WebSocket(api.browserWsUrl(project, target)); } catch (e) { error = msg(e); return; }
    ws = sock;
    sock.onopen = () => { connected = true; error = ''; sendViewport(true); };
    sock.onmessage = (ev) => {
      let m: any; try { m = JSON.parse(String(ev.data)); } catch { return; }
      if (m.kind === 'frame') { frame = `data:image/jpeg;base64,${m.data}`; frameW = m.w ?? 0; frameH = m.h ?? 0; frames++; }
      else if (m.kind === 'tabs') { tabs = m.list ?? []; active = m.active ?? active; const cur = tabs.find(x => x.id === active); if (cur) { url = cur.url; if (!addrFocused) addr = cur.url; } }
      else if (m.kind === 'nav') { url = m.url ?? ''; if (!addrFocused) addr = url; }
      else if (m.kind === 'error') { error = m.error ?? ''; }
      else if (m.kind === 'element') onElement(m);
      else if (m.kind === 'copied') copied?.(String(m.text ?? ''));
    };
    sock.onclose = () => { connected = false; if (ws === sock) { ws = null; if (data.browserOf(project).agent && !error) reconnectT = setTimeout(() => connect(active), 2000); } };
    sock.onerror = () => { try { sock.close(); } catch {} };
  }
  function close() { if (reconnectT) { clearTimeout(reconnectT); reconnectT = null; } const s = ws; ws = null; try { s?.close(); } catch {} connected = false; }
  function sendViewport(force = false) {
    const el = view; if (!el) return;
    const w = Math.max(240, Math.floor(el.clientWidth)), h = Math.max(200, Math.floor(el.clientHeight));
    if (!force && Math.abs(w - lastVp.w) < 8 && Math.abs(h - lastVp.h) < 8) return;
    lastVp = { w, h }; send({ kind: 'viewport', w, h });
  }
  // mouse coordinates: the image is shown 1:1 with the browser window (viewport = the area size), but we scale just in
  // case
  type Spot = { x: number; y: number };
  function pos(e: MouseEvent): Spot { const el = img!; const r = el.getBoundingClientRect(); const sx = frameW ? frameW / r.width : 1, sy = frameH ? frameH / r.height : 1; return { x: Math.round((e.clientX - r.left) * sx), y: Math.round((e.clientY - r.top) * sy) }; }
  const btn = (e: MouseEvent) => (e.button === 2 ? 'right' : e.button === 1 ? 'middle' : 'left');
  // (⌘ of a Mac is Ctrl there: the page's browser runs on Linux)
  const mods = (e: MouseEvent | KeyboardEvent) => (e.altKey ? 1 : 0) | (e.ctrlKey || e.metaKey ? 2 : 0) | (e.shiftKey ? 8 : 0);
  function mouse(type: string, e: MouseEvent) {
    if (Date.now() - touched < 800) return;   // (a browser that tells of a finger as of a mouse too)
    const p = pos(e);
    if (design) {
      if (type === 'mouseMoved') { const now = Date.now(); if (now - hoverT > 60) { hoverT = now; send({ kind: 'hover', x: p.x, y: p.y }); } }
      else if (type === 'mousePressed') inspect(p);
      return;
    }
    // (a move says the button that is held: without it nothing is selected by dragging)
    const moved = type === 'mouseMoved';
    send({ kind: 'mouse', type, x: p.x, y: p.y, button: moved ? (e.buttons & 1 ? 'left' : 'none') : btn(e), clickCount: moved ? 0 : e.detail || 1, modifiers: mods(e) });
  }
  function inspect(p: Spot) { if (!picking) { picking = true; send({ kind: 'inspect', x: p.x, y: p.y }); } }
  function wheel(e: WheelEvent) { e.preventDefault(); const p = pos(e); send({ kind: 'mouse', type: 'mouseWheel', x: p.x, y: p.y, deltaX: Math.round(e.deltaX), deltaY: Math.round(e.deltaY), modifiers: mods(e) }); }

  // A finger: a drag scrolls the page as far as the finger went, a tap presses, a long one is the right button. The page is told of it as of a mouse — a wheel, a press —, at the place where it began
  const SLOP = 8, LONG_MS = 500, TWICE_MS = 350;
  let touched = 0;
  let finger: { id: number; from: Spot; last: Spot; x: number; y: number; kind: 'down' | 'drag' | 'over'; long: ReturnType<typeof setTimeout> } | null = null;
  let owed = { x: 0, y: 0 }, turn = 0;
  let tapped = { at: 0, x: 0, y: 0, n: 0 };
  function press(p: Spot, button: 'left' | 'right', clickCount = 1) {
    if (design) return inspect(p);
    for (const type of ['mouseMoved', 'mousePressed', 'mouseReleased']) send({ kind: 'mouse', type, ...p, button: type === 'mouseMoved' ? 'none' : button, clickCount: type === 'mouseMoved' ? 0 : clickCount, modifiers: 0 });
    typedAnew();   // (the page's caret is where it was pressed: what was typed before is not under it any more)
  }
  function scrolled() { turn = 0; const p = finger?.from ?? lastFrom; if (owed.x || owed.y) send({ kind: 'mouse', type: 'mouseWheel', ...p, deltaX: owed.x, deltaY: owed.y, modifiers: 0 }); owed = { x: 0, y: 0 }; }
  let lastFrom: Spot = { x: 0, y: 0 };
  function fingerDown(e: PointerEvent) {
    if (e.pointerType === 'mouse') return;
    e.preventDefault(); touched = Date.now();   // (no mouse after it, and the keyboard's field keeps the focus)
    if (finger) { clearTimeout(finger.long); if (finger.kind === 'down') finger.kind = 'over'; return; }   // (a second finger is neither a tap nor a drag)
    const p = pos(e); lastFrom = p;
    try { (e.currentTarget as HTMLElement).setPointerCapture(e.pointerId); } catch {}
    finger = { id: e.pointerId, from: p, last: p, x: e.clientX, y: e.clientY, kind: 'down', long: setTimeout(() => { if (finger?.kind !== 'down') return; finger.kind = 'over'; try { navigator.vibrate?.(12); } catch {} press(p, 'right'); }, LONG_MS) };
  }
  function fingerMove(e: PointerEvent) {
    if (!finger || e.pointerId !== finger.id || finger.kind === 'over') return;
    if (finger.kind === 'down') { if (Math.hypot(e.clientX - finger.x, e.clientY - finger.y) < SLOP) return; finger.kind = 'drag'; clearTimeout(finger.long); }
    const p = pos(e); owed.x += finger.last.x - p.x; owed.y += finger.last.y - p.y; finger.last = p;
    turn ||= requestAnimationFrame(scrolled);
  }
  function fingerUp(e: PointerEvent) {
    if (!finger || e.pointerId !== finger.id) return;
    touched = Date.now(); clearTimeout(finger.long); const was = finger; finger = null;
    if (turn) { cancelAnimationFrame(turn); scrolled(); }
    if (was.kind !== 'down' || e.type === 'pointercancel') return;
    const twice = Date.now() - tapped.at < TWICE_MS && Math.hypot(e.clientX - tapped.x, e.clientY - tapped.y) < 24;
    tapped = { at: Date.now(), x: e.clientX, y: e.clientY, n: twice ? tapped.n + 1 : 1 };
    press(was.from, 'left', tapped.n);
  }

  // The keyboard of a computer goes to the page key by key; Ctrl+V and Ctrl+C are the clipboard of this device
  const isKey = (e: KeyboardEvent, code: string, key: string) => (e.ctrlKey || e.metaKey) && !e.altKey && (e.code === code || e.key.toLowerCase() === key);
  const pastes = (e: KeyboardEvent) => isKey(e, 'KeyV', 'v') || (e.shiftKey && e.key === 'Insert');
  const copies = (e: KeyboardEvent) => status?.copy === true && (isKey(e, 'KeyC', 'c') || (e.ctrlKey && e.key === 'Insert'));
  function key(type: 'keyDown' | 'keyUp', e: KeyboardEvent) {
    if (!design && pastes(e)) return;   // (the browser gives its `paste` by itself, if the key is left to it)
    e.preventDefault();
    if (design) { if (e.key === 'Escape' && type === 'keyDown') setDesign(false); return; }
    if (copies(e)) { if (type === 'keyDown' && !e.repeat) copy(); return; }
    send(keyMessage(type, { key: e.key, code: e.code, modifiers: mods(e) }));
  }
  function paste(e: ClipboardEvent) { const txt = e.clipboardData?.getData('text'); if (txt) { e.preventDefault(); send({ kind: 'text', text: txt }); } }
  /** What is selected on the page, into the clipboard of this device. The page's word comes a moment after the press, and a browser that writes there only within one is given the promise of it; nothing selected — nothing is written */
  let copied: ((text: string) => void) | null = null;
  async function copy() {
    const word = new Promise<string>((ok, no) => { const late = setTimeout(() => no(new Error('late')), 4000); copied = (x) => { clearTimeout(late); copied = null; if (x) ok(x); else no(new Error('nothing')); }; });
    send({ kind: 'copy' });
    try {
      if (typeof ClipboardItem === 'function' && navigator.clipboard?.write) await navigator.clipboard.write([new ClipboardItem({ 'text/plain': word.then(x => new Blob([x], { type: 'text/plain' })) })]);
      else await navigator.clipboard.writeText(await word);
      toast(t('abrowser.copied'));
    } catch { const text = await word.catch(() => ''); if (text) toast(t('abrowser.notCopied'), 'bad'); }
  }

  // The keyboard of a phone: it comes up for a field, so there is one, out of sight; what changes in it goes to the page. It is emptied after a line and when it is left: what was typed may be a password
  let field = $state<HTMLTextAreaElement | null>(null);
  let typing = $state(false);
  let typed = '';
  const fingers = (typeof matchMedia === 'function' && matchMedia('(any-pointer: coarse)').matches) || (typeof navigator !== 'undefined' && navigator.maxTouchPoints > 0);
  const tapKey = (k: string) => { for (const type of ['keyDown', 'keyUp'] as const) send(keyMessage(type, { key: k, code: k, modifiers: 0 })); };
  function typedAnew() { if (!field) return; typed = typing ? PAD : ''; field.value = typed; if (typing) field.setSelectionRange(typed.length, typed.length); }
  function onTyped(e: Event) {
    const now = field!.value, d = typedSince(typed, now); typed = now;
    for (let i = 0; i < d.back; i++) tapKey('Backspace');
    d.text.split('\n').forEach((line, i) => { if (i) tapKey('Enter'); if (line) send({ kind: 'text', text: line }); });
    // (a word being put together is left alone: a field changed under it loses the word)
    if (!now.startsWith(PAD) || d.text.includes('\n') || (now.length > 400 && !(e as InputEvent).isComposing)) typedAnew();
  }
  function onFieldKey(e: KeyboardEvent) { if (!isMove(e.key) || e.isComposing) return; e.preventDefault(); tapKey(e.key); typedAnew(); }
  /** (the press leaves the focus where it is: it is the press that says whether the keyboard is up) */
  function keyboard() { if (typing) field?.blur(); else field?.focus({ preventScroll: true }); }
  function go() { const u = addr.trim(); if (!u) return; send({ kind: 'nav', url: u }); }
  $effect(() => { refresh(); });
  $effect(() => { if (status?.running && data.browserOf(project).agent && !ws) connect(); });
  // the flag is on, Chromium is installed but not running (a workspace restart before the autostart) — bring it up
  // ourselves once
  let autoTried = false;
  $effect(() => { if (status && status.installed && !status.running && data.browserOf(project).agent && !busy && !autoTried) { autoTried = true; enable(); } });
  $effect(() => { const el = view; if (!el) return; ro = new ResizeObserver(() => sendViewport()); ro.observe(el); return () => ro?.disconnect(); });
  onDestroy(() => { if (finger) clearTimeout(finger.long); if (turn) cancelAnimationFrame(turn); close(); });
</script>

<div class="abrowser">
  {#if error && !connected}<div class="composer-error ab-error">{error} <button class="xs" onclick={() => { error = ''; refresh(); if (status?.running) connect(); }}>{t('browser.reload')}</button></div>{/if}
  {#if !status}<div class="muted sm">{t('common.loading')}</div>
  {:else if !status.installed}
    <div class="ab-setup"><p class="muted sm">{t('abrowser.notInstalled')}</p><button class="sm primary ab-install" disabled={busy} onclick={install}><Icon name="download" size="s" /> {t('abrowser.install')}</button></div>
  {:else if !status.running || !data.browserOf(project).agent}
    <div class="ab-setup"><p class="muted sm">{t('abrowser.off')}</p><button class="sm primary ab-enable" disabled={busy} onclick={enable}><Icon name="globe" size="s" /> {busy ? t('abrowser.starting') : t('abrowser.enable')}</button></div>
  {:else}
    <div class="ab-bar">
      <select class="sm ab-tabs" aria-label={t('abrowser.tabs')} value={active} onchange={(e) => connect((e.currentTarget as HTMLSelectElement).value)}>{#each tabs as tb (tb.id)}<option value={tb.id}>{tb.title || tb.url || tb.id.slice(0, 6)}</option>{/each}</select>
      <button class="icon xs ghost" title={t('abrowser.newTab')} aria-label={t('abrowser.newTab')} onclick={() => send({ kind: 'newtab', url: 'about:blank' })}><Icon name="plus" size="s" /></button>
      <button class="icon xs ghost" title={t('abrowser.back')} aria-label={t('abrowser.back')} onclick={() => send({ kind: 'back' })}><Icon name="chevronLeft" size="s" /></button>
      <button class="icon xs ghost" title={t('abrowser.forward')} aria-label={t('abrowser.forward')} onclick={() => send({ kind: 'forward' })}><Icon name="chevronRight" size="s" /></button>
      <button class="icon xs ghost" title={t('browser.reload')} aria-label={t('browser.reload')} onclick={() => send({ kind: 'reload' })}><Icon name="refresh" size="s" /></button>
      <input class="sm mono ab-addr" bind:value={addr} aria-label={t('abrowser.address')} placeholder="http://127.0.0.1:3000" onfocus={() => (addrFocused = true)} onblur={() => { addrFocused = false; addr = url; }} onkeydown={(e) => { if (e.key === 'Enter') { go(); (e.currentTarget as HTMLInputElement).blur(); } }} />
      {#if fingers}<button class="icon xs ghost ab-keyboard" class:active={typing} title={t('abrowser.keyboard')} aria-label={t('abrowser.keyboard')} aria-pressed={typing} disabled={!frame} onpointerdown={(e) => e.preventDefault()} onmousedown={(e) => e.preventDefault()} onclick={keyboard}><Icon name="keyboard" size="s" /></button>{/if}
      <button class="xs ab-design" class:primary={design} title={t('design.hint')} aria-pressed={design} onclick={() => setDesign(!design)}><Icon name="crosshair" size="s" /> <span class="hide-p">{t('design.toggle')}</span></button>
      <button class="xs ghost ab-off" disabled={busy} title={t('browser.off')} onclick={disable}><Icon name="x" size="s" /> <span class="hide-p">{t('browser.off')}</span></button>
    </div>
    {#if design}<div class="muted xs ab-design-hint" role="status">{t('design.hint')}</div>{/if}
    <div class="ab-view" class:design bind:this={view}>
      {#if frame}
        <!-- the image is the browser window itself: clicks, the wheel and the keyboard go to the page (like a terminal), hence the surface is
             application -->
        <!-- svelte-ignore a11y_no_noninteractive_tabindex -->
        <!-- svelte-ignore a11y_no_noninteractive_element_interactions -->
        <div class="ab-surface" role="application" aria-label={t('abrowser.frameAlt')} tabindex="0"
          onmousedown={(e) => { (e.currentTarget as HTMLElement).focus(); mouse('mousePressed', e); }} onmouseup={(e) => mouse('mouseReleased', e)} onmousemove={(e) => mouse('mouseMoved', e)} onwheel={wheel} oncontextmenu={(e) => e.preventDefault()}
          onpointerdown={fingerDown} onpointermove={fingerMove} onpointerup={fingerUp} onpointercancel={fingerUp}
          onkeydown={(e) => key('keyDown', e)} onkeyup={(e) => key('keyUp', e)} onpaste={paste}>
          <img bind:this={img} class="ab-frame" src={frame} alt="" draggable="false" data-frames={frames} />
        </div>
        {#if fingers}<textarea bind:this={field} class="ab-type" rows="1" tabindex="-1" aria-label={t('abrowser.typeHere')} autocomplete="off" autocapitalize="off" spellcheck="false" enterkeyhint="enter" onfocus={() => { typing = true; typedAnew(); }} onblur={() => { typing = false; typedAnew(); }} oninput={onTyped} onkeydown={onFieldKey}></textarea>{/if}
      {:else}<div class="muted sm ab-wait" role="status">{connected ? t('abrowser.waitingFrame') : t('abrowser.connecting')}</div>{/if}
    </div>
    <div class="muted xs ab-status"><span class="mono ell">{url || '—'}</span>{#if status.mcp}<span class="ab-mcp" title={t('abrowser.mcpHint')}>· MCP</span>{/if}</div>
  {/if}
</div>

<style>
  .abrowser { display: flex; flex-direction: column; height: 100%; min-height: 0; gap: 6px; }
  .ab-bar { display: flex; align-items: center; gap: 4px; flex-wrap: wrap; }
  .ab-tabs { max-width: 160px; }
  .ab-addr { flex: 1 1 160px; min-width: 120px; }
  @media (max-width: 359px) { .ab-addr { flex-basis: 72px; min-width: 72px; } }   /* (two rows with "Keyboard" too: the address stands whole under the page) */
  .ab-view { position: relative; flex: 1; min-height: 0; overflow: hidden; background: var(--bg-3); border: 1px solid var(--line-1); border-radius: var(--r-2); display: flex; align-items: flex-start; justify-content: flex-start; }
  .ab-surface { display: block; max-width: 100%; max-height: 100%; outline: none; cursor: default; user-select: none; -webkit-user-select: none; touch-action: none; -webkit-touch-callout: none; }
  .ab-view.design .ab-surface { cursor: crosshair; }
  .ab-view.design { outline: 2px solid var(--accent); outline-offset: -2px; }
  .ab-design-hint { padding: 0 2px; white-space: nowrap; overflow: hidden; text-overflow: ellipsis; }
  .ab-surface:focus-visible { box-shadow: inset 0 0 0 2px var(--accent); }
  .ab-frame { display: block; max-width: 100%; max-height: 100%; -webkit-user-drag: none; pointer-events: none; }
  /* (16 px: Safari brings a field of smaller letters closer; seen it is not, and nothing under it is in its way) */
  .ab-type { position: absolute; left: 0; bottom: 0; width: 1px; height: 1px; min-height: 0; padding: 0; border: 0; opacity: 0; resize: none; overflow: hidden; font-size: 16px; caret-color: transparent; pointer-events: none; }
  .ab-wait { padding: 12px; }
  .ab-setup { display: flex; flex-direction: column; gap: 8px; align-items: flex-start; padding: 6px 0; }
  .ab-status { display: flex; gap: 6px; min-width: 0; padding: 0 2px; }
  .ab-status .ell { min-width: 0; }
  .ab-error { display: flex; align-items: center; gap: 8px; flex-wrap: wrap; }
</style>
