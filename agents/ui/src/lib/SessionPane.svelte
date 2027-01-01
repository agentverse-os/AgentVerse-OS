<script lang="ts">
  // Session card renderings: Chat | CLI | Shell | Files | Git over one workspace session. CLI is terminal mode: the agent's
  // native TUI on the same conversation in the session PTY; while it is attached the headless process is stopped, a send
  // from the chat closes the TUI and returns the session to the chat (agentd keeps the "one live process" rule). Shell is a
  // PTY in the session cwd bound to it (`session` on the PTY, removed with the session); Files and Git — the agentd API; the
  // tab is remembered per session. For a "bare" terminal (kind = pty) the tabs are Shell | Files | Git.
  import { untrack } from 'svelte';
  import { api, type PtyInfo, type SessionInfo } from './api';
  import { ui, data, msg, engineIcon, engineTitle, runnable, hasTui } from './state.svelte';
  import { toast } from './toast.svelte';
  import Chat from './Chat.svelte';
  import Term from './Term.svelte';
  import WsFiles from './WsFiles.svelte';
  import WsGit from './WsGit.svelte';
  import Preview from './Preview.svelte';
  import { t } from './i18n';
  import Icon from './Icon.svelte';
  import BotBanner from './BotBanner.svelte';
  import ViewTabs from './ViewTabs.svelte';
  import type { PaneViews, ViewTab } from './botViews';
  import { roomName, wantRoom } from './roomPlace';
  // `views` — the section of bots: the bot's views stand in the row after the pane's own tabs, and one of them, when selected, over the conversation — which stays
  // drawn under it, as it was (its place in the feed, the draft, the attachments, a worker's terminal: nothing is made anew when the owner comes back). Without it
  // the pane is as before. `room` — the chat is a bot's place in a room of the bots: its feed alone, read only — no terminal, no files, no changes, no field
  // (Chat.svelte). Who shows it from the room says which room it is, null — one that is gone; anywhere else the hub's record of the chat says it, or the bots'
  // records do `looked` — it is the chat the owner looks at: of the cards of the canvas the one he has picked. What stands in another is not read by him
  let { project, id, kind = 'session', cwd = '', onchange, compact = false, hide = [], views, room, looked = true }: { project: string; id: string; kind?: 'session' | 'pty'; cwd?: string; onchange?: () => void; compact?: boolean; hide?: string[]; views?: PaneViews; room?: { id: string; name: string } | null; looked?: boolean } = $props();
  const paneUid = $props.id();
  /** the room a mark or a record names; '' — of a room that is gone; null — an ordinary chat. `lost` — the one the list of the rooms, read for it, does not have */
  const marked = $derived(room === undefined && kind === 'session' ? data.roomOf(project, id) : null);
  let lost = $state('');
  $effect(() => { const at = marked; if (at) untrack(() => void wantRoom(at).then((there) => { if (there === false) lost = at; })); });
  const place = $derived.by((): { id: string; name: string } | null | undefined => {
    if (room !== undefined) return room; const at = marked, info = data.infoOf({ project, kind: 'session', id }) as SessionInfo | null;
    return at === null ? undefined : at && at !== lost ? { id: at, name: roomName(at, info) } : null;
  });
  type Tab = 'chat' | 'cli' | 'shell' | 'files' | 'git' | 'preview';
  // "Preview" — only for workspaces with the dev server preview enabled; off by default a retired engine's conversation has
  // no CLI tab: its native TUI is never started again; nor has one of an engine with no terminal interface of its own
  // (DeepSeek Harness)
  const tabs = $derived(place !== undefined ? (['chat'] as Tab[]) : ([...(kind === 'session' ? ['chat', 'cli', 'shell', 'files', 'git'] : ['shell', 'files', 'git']), ...(data.browserOf(project).preview && ui.isNarrow ? ['preview'] : [])]).filter(x => !hide.includes(x) && !(x === 'cli' && kind === 'session' && (!runnable(data.infoOf({ project, kind: 'session', id })) || !hasTui((data.infoOf({ project, kind: 'session', id }) as SessionInfo | null)?.agent)))) as Tab[]);
  const LS = $derived(`cloudos.agents.tab.${project}:${id}`);
  function readTab() { try { const s = localStorage.getItem(LS) as Tab | null; if (s && tabs.includes(s)) return s; } catch {} return tabs[0]; }
  let tab = $state<Tab>(readTab());
  let loadedPane = '';
  $effect(() => { if (loadedPane !== LS) { loadedPane = LS; tab = readTab(); } else if (!tabs.includes(tab)) tab = tabs[0]; });
  // a tab asked for from elsewhere (ui.openPane: "Open in the Git panel" of a worker's copy) — taken once (everything is read before
  // the conditions: Svelte 5.57 keeps what an effect's last run read)
  $effect(() => { const want = ui.paneTab; const k = `${project}:${id}`; const list = tabs; if (!want || want.key !== k || !list.includes(want.tab as Tab)) return; tab = want.tab as Tab; ui.paneTab = null; });
  $effect(() => { try { localStorage.setItem(LS, tab); } catch {} });
  const info = $derived(kind === 'session' ? (data.infoOf({ project, kind: 'session', id }) as SessionInfo | null) : null);
  const agent = $derived(info?.agent ?? 'claude');
  const label: Record<Tab, () => string> = { chat: () => t('agents.tabChat'), cli: () => t('cli.tab'), shell: () => t('agents.tabShell'), files: () => t('agents.tabFiles'), git: () => t('agents.tabGit'), preview: () => t('browser.tab') };
  const icon = (x: Tab) => (x === 'chat' ? 'chat' : x === 'cli' ? engineIcon(agent) : x === 'shell' ? 'terminal' : x === 'files' ? 'folder' : x === 'preview' ? 'globe' : 'git');
  /** the row of a bot's conversation: the pane's own tabs, then the bot's views */
  const own = (k: string) => (tabs as string[]).includes(k);
  // …and what the row says of the conversation while a view of the bot covers it: how many live messages came meanwhile — a number on
  // "Chat", gone when the owner is back on it —, and that the conversation waits for his decision (a permission, an agent's question: the
  // tree's word, as the bot's list has it) — a mark on "Chat" in the warning's colour while it waits, before the number. The feed is left
  // as it is A low screen: the conversation laid out in width — the feed the whole height, the composer a column beside it (Chat.svelte
  // says when) — has no room over the feed: a worker's strip and the lines of the section of bots (`views.lead`) stand at the column's top
  // then, not over the feed the whole width (pass B: they took 58 px and more of a feed of 240). The pane's other tabs (CLI, terminal,
  // files) keep them where they were.
  let side = $state(false);
  const low = $derived(side && tab === 'chat');
  let unseen = $state(0);
  $effect(() => { const covered = !!views?.sel; const onChat = tab === 'chat'; if (!covered && onChat) unseen = 0; });
  function onfresh(n: number) { if (views?.sel) unseen += n; }
  const waits = $derived(info?.status === 'waiting');
  const chatTab = $derived.by((): ViewTab => { const n = unseen; const w = waits; return { key: 'chat', label: label.chat(), icon: icon('chat'), n: n || undefined, news: true, waits: w, name: w ? t('bots.v.chatWaits') : n ? t('bots.v.chatN', { n }) : undefined }; });
  const rowItems = $derived(views ? [...tabs.map((x): ViewTab => (x === 'chat' ? chatTab : { key: x, label: label[x](), icon: icon(x) })), ...views.items] : []);
  function pickView(k: string) { if (own(k)) { tab = k as Tab; views?.pick(null); } else views?.pick(k); }
  function tabKey(e: KeyboardEvent, x: Tab) {
    const at = tabs.indexOf(x);
    const next = e.key === 'ArrowRight' ? (at + 1) % tabs.length : e.key === 'ArrowLeft' ? (at - 1 + tabs.length) % tabs.length : e.key === 'Home' ? 0 : e.key === 'End' ? tabs.length - 1 : -1;
    if (next < 0) return;
    e.preventDefault(); tab = tabs[next];
    (e.currentTarget as HTMLElement).parentElement?.querySelectorAll<HTMLButtonElement>('[role="tab"]')[next]?.focus();
  }
  // session shell: a live PTY with session == id (not a TUI), otherwise
  // created in its cwd
  let shell = $state<PtyInfo | null>(null);
  let shellErr = $state('');
  async function ensureShell(fresh = false) {
    shellErr = '';
    try {
      if (kind === 'pty') { shell = { id } as PtyInfo; return; }
      if (!fresh) { const mine = (await api.ptys(project)).filter(p => p.session === id && !p.tui && p.alive); if (mine.length) { shell = mine[mine.length - 1]; return; } }
      shell = await api.ptyCreate(project, { cwd, session: id, title: `shell · ${id.slice(0, 8)}` });
      onchange?.();
    } catch (e) { shellErr = msg(e); }
  }
  $effect(() => { if (tab === 'shell' && !shell) ensureShell(); });
  async function restartShell() { if (shell && kind === 'session') { try { await api.ptyKill(project, shell.id); } catch {} } shell = null; await ensureShell(true); }
  // terminal mode: the PTY with tui == true of this session; "Bypass" is remembered per session in the browser — for the engine it was switched on for:
  // a chat that goes to another engine does not take it along. ('1' — kept from before, when a chat had one engine: it is that engine's, and is written
  // so once the chat's record says which)
  const LSB = $derived(`cloudos.agents.bypass.${project}:${id}`);
  function readBypass() { try { const v = localStorage.getItem(LSB), on = info?.agent; if (v === '1' && on) localStorage.setItem(LSB, on); return v === '1' || v === agent; } catch { return false; } }
  let bypass = $state(readBypass());
  let bypassOf = untrack(() => `${LSB} ${info?.agent}`);
  $effect(() => { const k = `${LSB} ${info?.agent}`; untrack(() => { if (k === bypassOf) return; bypassOf = k; bypass = readBypass(); bypassAllowed = null; }); });
  let cli = $state<PtyInfo | null>(null);
  let termRef = $state<{ attach: (files: File[]) => Promise<void>; sendKey: (seq: string) => boolean } | null>(null);
  let cliConn = $state<'connecting' | 'live' | 'exited' | 'lost'>('connecting');
  let attachInput = $state<HTMLInputElement | null>(null);
  function attachFiles(e: Event) { const inp = e.currentTarget as HTMLInputElement; const files = Array.from(inp.files ?? []); inp.value = ''; if (files.length) termRef?.attach(files); }
  let cliErr = $state('');
  let cliBusy = $state(false);
  let cliExit = $state<number | null>(null);
  // is the bypass mode allowed by the workspace policy (the session caps from agentd; for
  // Codex always)
  let bypassAllowed = $state<boolean | null>(null);
  async function loadCaps() { try { const r = await api.sessionGet(project, id); bypassAllowed = r.caps?.bypass_allowed ?? true; } catch {} }
  async function findCli() { try { const mine = (await api.ptys(project)).filter(p => p.session === id && p.tui && p.alive); cli = mine.length ? mine[mine.length - 1] : null; } catch {} }
  async function connectCli() {
    if (cliBusy) return;
    cliBusy = true; cliErr = '';
    try { cli = await api.sessionTui(project, id, { bypass }); cliExit = null; toast(t('toast.cliOn'), 'info'); onchange?.(); } catch (e) { cliErr = msg(e); } finally { cliBusy = false; }
  }
  // closed TUIs: the core poll lags by several seconds, and its `tui` must not bring a dead PTY back to the
  // screen
  const dead = new Set<string>();
  async function disconnectCli() {
    if (cliBusy) return;
    cliBusy = true; if (cli) dead.add(cli.id);
    try { await api.sessionTuiStop(project, id); toast(t('toast.cliOff'), 'info'); } catch {}
    cli = null; cliBusy = false; onchange?.();
  }
  async function toggleBypass() { bypass = !bypass; try { localStorage.setItem(LSB, bypass ? agent : '0'); } catch {} if (cli) await connectCli(); }
  // keys for the TUI from the phone (the mobile keyboard lacks them): arrows, Enter, Esc — straight into the PTY, the focus is
  // not taken from the terminal
  const KEYS: [string, string, string][] = [['↑', '\x1b[A', 'Up'], ['↓', '\x1b[B', 'Down'], ['⏎', '\r', 'Enter'], ['Esc', '\x1b', 'Escape']];
  function sendKey(seq: string) { if (cliConn === 'live') termRef?.sendKey(seq); }
  // every time the tab opens we check with agentd: the TUI may have been closed by a send from the chat (the PTY removed) or attached
  // from another device
  $effect(() => { if (tab === 'cli') { findCli(); if (bypassAllowed === null) loadCaps(); } });
  $effect(() => { const other = info?.tui; if (tab === 'cli' && !cli && other && !dead.has(other)) cli = { id: other } as PtyInfo; });
  $effect(() => { if (info?.alive && cli) cli = null; });
</script>

{#snippet controls()}
    {#if tab === 'shell' && kind === 'session'}<button class="xs ghost" title={t('agents.shellRestartHint')} onclick={restartShell}><Icon name="refresh" size="s" /> {t('agents.shellRestart')}</button>{/if}
    {#if tab === 'cli' && cli}
      <span class="keys" role="group" aria-label={t('wsux.terminalKeys')}>{#each KEYS as [label, seq, name] (name)}<button class="key" disabled={cliConn !== 'live'} title={name} aria-label={name} onpointerdown={(e) => e.preventDefault()} onclick={() => sendKey(seq)}>{label}</button>{/each}</span>
      <input type="file" accept="image/*,.pdf,.txt,.md,.json,.csv,.log" multiple hidden bind:this={attachInput} onchange={attachFiles} />
      <button class="clipbtn" title={t('cli.attach')} aria-label={t('cli.attach')} onclick={() => attachInput?.click()}><Icon name="clip" size="s" /></button>
      <span class="cstate"><span class="dot" class:ok={cliConn === 'live'} class:warn={cliConn !== 'live'}></span> {cliConn === 'live' ? t('cli.connected') : cliConn === 'lost' ? t('agents.reconnecting') : t('agents.connecting')}</span>
      <button class="xs ghost" class:on={bypass && bypassAllowed !== false} title={bypassAllowed === false ? t('cmp.bypassBlocked') : t('cli.bypassHint')} onclick={toggleBypass} disabled={cliBusy || bypassAllowed === false}><Icon name="shield" size="s" /> {t('cli.bypass')}</button>
      <button class="xs ghost" title={t('cli.restart')} onclick={connectCli} disabled={cliBusy}><Icon name="refresh" size="s" /> <span class="hide-c">{t('cli.restart')}</span></button>
      <button class="xs ghost" title={t('cli.disconnect')} onclick={disconnectCli} disabled={cliBusy}><Icon name="x" size="s" /> <span class="hide-c">{t('cli.disconnect')}</span></button>
    {/if}
{/snippet}

{#snippet sideLead()}{#if info?.bot?.kind === 'worker'}<BotBanner {info} fold />{/if}{@render views?.lead?.()}{/snippet}

{#snippet body()}
  {#if tab === 'cli' && cli && cliErr}<div class="err" role="alert">{cliErr}</div>{/if}
  <div class="body" id="{paneUid}-body" role={room === undefined ? 'tabpanel' : undefined} aria-labelledby={room === undefined ? `${paneUid}-${tab}` : undefined}>
    {#if tab === 'chat'}
      <Chat {project} {id} {onchange} onfresh={views ? onfresh : undefined} onside={(s) => (side = s)} covered={!!views?.sel} {looked} lead={info?.bot?.kind === 'worker' || views?.lead ? sideLead : undefined} room={place} />
    {:else if tab === 'cli'}
      {#if cli}{#key cli.id}<Term bind:this={termRef} {project} id={cli.id} onconnection={(state) => (cliConn = state)} onexit={(code) => { if (cli) dead.add(cli.id); cli = null; cliExit = code; onchange?.(); }} />{/key}
      {:else}
        <div class="start">
          <span class="av {agent} lg"><Icon name={engineIcon(agent)} /></span>
          <b>{agent === 'codex' ? 'Codex CLI' : engineTitle(agent)} · {t('cli.inTerminal')}</b>
          <p class="muted sm">{t('cli.hint')}</p>
          <label class="opt" class:dis={bypassAllowed === false}><button class="switch" class:on={bypass && bypassAllowed !== false} aria-pressed={bypass} aria-label={t('cli.bypassLong')} disabled={bypassAllowed === false} onclick={toggleBypass}></button><span><b class="sm">{t('cli.bypassLong')}</b><span class="muted xs">{bypassAllowed === false ? t('cmp.bypassBlocked') : t('cli.bypassHint')}</span></span></label>
          <div class="row">
            <button class="primary" onclick={connectCli} disabled={cliBusy}><Icon name="play" size="s" /> {cliBusy ? t('cli.connecting') : t('cli.connect')}</button>
            {#if cliExit != null}<span class="muted xs">{t('cli.exitedNote', { code: cliExit })}</span>{/if}
          </div>
          {#if cliErr}<div class="err">{cliErr}</div>{/if}
        </div>
      {/if}
    {:else if tab === 'shell'}
      {#if shellErr}<div class="err">{shellErr}</div>
      {:else if shell}{#key shell.id}<Term {project} id={shell.id} onexit={() => { if (kind === 'session') shell = null; onchange?.(); }} />{/key}
      {:else}<div class="muted hint">{t('agents.connecting')}</div>{/if}
    {:else if tab === 'files'}
      <WsFiles {project} root={cwd} {id} />
    {:else if tab === 'preview'}
      <Preview {project} />
    {:else}
      <WsGit {project} {cwd} />
    {/if}
  </div>
{/snippet}

<div class="pane" class:compact class:with-views={!!views}>
  <!-- a worker of a workspace bot: whose it is, wherever the conversation is open -->
  {#if info?.bot?.kind === 'worker' && !low}<BotBanner {info} />{/if}
  {#if views}
    <!-- the section of bots: one row, its tabs and the bot's views (none when there is one tab); the conversation stays drawn under a
         view of the bot -->
    {#if rowItems.length > 1}
      <div class="tabs views" class:one={!!views.sel}>
        <ViewTabs items={rowItems} sel={views.sel ?? tab} onpick={pickView} label={views.label} uid={paneUid} panelOf={(k) => (own(k) ? `${paneUid}-body` : `${paneUid}-view`)} />
        <span class="sp"></span>
        {#if views.sel}{@render views.tools?.()}{:else}{@render controls()}{/if}
      </div>
    {/if}
    <div class="vstack">
      <div class="vconv" class:off={!!views.sel}>{#if !low}{@render views.lead?.()}{/if}{@render body()}</div>
      {#if views.sel}<div class="vover" id="{paneUid}-view" role="tabpanel" aria-labelledby="{paneUid}-{views.sel}">{@render views.body()}</div>{/if}
    </div>
  {:else}
  <!-- (over its room a bot's chat is all there is) -->
  {#if room === undefined}<div class="tabs">
    <div class="tab-list" role="tablist" aria-label={t('agents.sessionViews')}>
      {#each tabs as x (x)}<button id="{paneUid}-{x}" class="tab" class:active={tab === x} role="tab" title={label[x]()} aria-label={label[x]()} aria-selected={tab === x} aria-controls="{paneUid}-body" tabindex={tab === x ? 0 : -1} onclick={() => (tab = x)} onkeydown={(e) => tabKey(e, x)}><Icon name={icon(x)} size="s" /><span>{label[x]()}</span></button>{/each}
    </div>
    <span class="sp"></span>
    {@render controls()}
  </div>{/if}
  {@render body()}
  {/if}
</div>

<style>
  .pane { display: flex; flex-direction: column; height: 100%; min-height: 0; min-width: 0; container: pane / inline-size; }
  .tabs { display: flex; flex-wrap: wrap; align-items: center; gap: 3px; padding: 0 0 3px; margin-bottom: 4px; border-bottom: 1px solid var(--line-1); }
  .tab-list { display: flex; align-items: center; gap: 1px; flex-shrink: 0; }
  .tabs .tab { display: inline-flex; align-items: center; gap: 5px; height: 24px; padding: 0 8px; border-radius: var(--r-1); border: 0; background: transparent; color: var(--fg-3); font-size: 12px; font-weight: 500; }
  .tabs .tab:hover { background: var(--bg-3); color: var(--fg-1); }
  .tabs .tab.active { background: var(--bg-3); color: var(--fg-1); box-shadow: inset 0 -2px 0 var(--accent); border-radius: var(--r-1) var(--r-1) 0 0; }
  .tabs button.on { background: var(--accent-soft); color: var(--accent); }
  .compact .tabs { padding-bottom: 2px; margin-bottom: 3px; }
  .compact .tabs .tab { padding: 0 7px; font-size: 11.5px; height: 22px; }
  .cstate { display: inline-flex; align-items: center; gap: 6px; font-size: 11.5px; color: var(--fg-3); margin-right: 4px; }
  .keys { display: inline-flex; gap: 2px; margin-right: 4px; }
  .keys .key { height: 22px; min-width: 24px; padding: 0 5px; border-radius: 5px; border: 1px solid var(--line-2); background: var(--bg-3); color: var(--fg-2); font-family: var(--mono); font-size: 11px; line-height: 1; touch-action: manipulation; }
  .clipbtn { display: inline-grid; place-items: center; height: 22px; min-width: 24px; margin-right: 4px; border-radius: 5px; border: 1px solid var(--line-2); background: var(--bg-3); color: var(--fg-2); cursor: pointer; }
  .clipbtn:hover { color: var(--fg-1); border-color: var(--line-1); }
  .keys .key:active { background: var(--accent-soft); color: var(--accent); }
  /* In a narrow card the active tab label stays visible. (To 480 px: six tabs with their names and "restart" are 441 px, and a column of an
     unfolded Fold, 593 px, showed marks alone.) */
  @container pane (max-width: 1000px) { .hide-c { display: none; } }
  @container pane (max-width: 479.98px) { .tabs .tab:not(.active) span { display: none; } .tabs .tab { padding: 0 9px; } }
  @container card (max-width: 460px) { .tabs .tab:not(.active) span { display: none; } .tabs .tab { padding: 0 9px; } .hide-c { display: none; } }
  /* A phone and every finger: the row is 32 px high to the eye and 44 px to the finger (the row was 47 px for words of 16; the rows of the
     composer — app.css). The hit area of a button (`::after`) reaches 5 px over the row, up to the buttons of the card's header, and 7 px
     under it, over the feed's edge. */
  @media (max-width: 599px), (pointer: coarse) {
    .tabs, .compact .tabs { flex-wrap: wrap; padding-bottom: 0; margin-bottom: 1px; gap: 2px; }
    .tabs .tab, .compact .tabs .tab { min-width: 44px; padding: 0 10px; font-size: 12px; touch-action: manipulation; }
    .tabs > .xs, .keys .key, .clipbtn { min-width: 44px; }
    .tabs .tab, .compact .tabs .tab, .tabs > button, .keys .key, .clipbtn { position: relative; z-index: 1; height: 32px; min-height: 32px !important; }
    .tabs .tab::after, .tabs > button::after, .keys .key::after, .clipbtn::after { content: ''; position: absolute; inset: -5px 0 -7px; }
    .tabs > button::after, .keys .key::after, .clipbtn::after { inset: -6px 0 -8px; }   /* (from inside of their border) */
  }
  /* …and in a card as narrow as three columns of a tablet (210–229 px) the five of them were 240 px: "Git" stood past the edge of the card, where no finger
     reaches it. A sixth one ("Preview") is reached by a scroll of the row, which is as much higher as its hit areas need (ViewTabs.svelte) */
  @media (pointer: coarse) {
    @container card (max-width: 260px) {
      .compact .tabs .tab { min-width: 33px !important; padding: 0 6px; gap: 4px; }
      .compact .tab-list { flex: 0 1 auto; min-width: 0; overflow: auto hidden; scrollbar-width: none; overscroll-behavior-x: contain; padding-block: 5px 7px; margin-block: -5px -7px; }
      .compact .tab-list .tab { flex: none; }
    }
    /* (the row over them is 28 px high there: they leave a finger the edge between the two) */
    @container card (max-width: 251.98px) { .compact .tabs .tab::after { top: 0; } }
  }
  .sp { flex: 1; }
  /* the section of bots: the row is a container (ViewTabs.svelte names only the selected tab under 560 px); a view of the bot stands
     over the conversation, which keeps its layout and its scroll hidden under it */
  .tabs.views { container: views / inline-size; }
  /* (a view of the bot has one button, "reload": it stays at the end of the row, the tabs give way and scroll — on the outer screen of a Fold it
     went to a line of its own; the row of a terminal has more of them and wraps) */
  .tabs.views.one { flex-wrap: nowrap; }
  .vstack { position: relative; flex: 1; min-height: 0; min-width: 0; display: flex; flex-direction: column; }
  .vconv { flex: 1; min-height: 0; min-width: 0; display: flex; flex-direction: column; }
  .vconv.off { visibility: hidden; }
  .vover { position: absolute; inset: 0; display: flex; flex-direction: column; min-height: 0; min-width: 0; }
  .body { flex: 1; min-height: 0; display: flex; }
  .body > :global(*) { flex: 1; min-height: 0; min-width: 0; }
  .start { display: flex; flex-direction: column; align-items: flex-start; gap: 10px; max-width: 560px; margin: 8px auto; padding: 18px 20px; border: 1px solid var(--line-1); border-radius: var(--r-2); background: var(--bg-2); align-self: flex-start; }
  .start p { margin: 0; line-height: 1.45; }
  .opt { display: flex; align-items: flex-start; gap: 10px; cursor: pointer; }
  .opt.dis { opacity: .55; cursor: not-allowed; }
  .opt > span { display: flex; flex-direction: column; gap: 2px; }
  .start .row { display: flex; align-items: center; gap: 10px; flex-wrap: wrap; }
  .err { color: var(--bad); font-size: 12.5px; padding: 8px; }
  .muted { color: var(--fg-3); }
  .hint { font-size: 12.5px; padding: 8px; }
</style>
