<script lang="ts">
  // Frame of the "Agents" app: the section column on the left, the section panel, the main area, the inspector; on the
  // phone — the bottom section bar and a slide-out panel. Data is polled while a section is open.
  import { onMount, untrack } from 'svelte';
  import { ui, data, SECTIONS, hardReload } from './lib/state.svelte';
  import { prefs } from './lib/prefs.svelte';
  import { t, tn, lang } from './lib/i18n';
  import { api, agents } from './lib/api';
  import { toast, toasts } from './lib/toast.svelte';
  import { begin, chatsOnly, wake } from './lib/chatFiles.svelte';
  import { againFull, flushOutbox, flushRooms, outboxVersion, roomsTold, takeGone } from './lib/outbox';
  import { unsent } from './lib/unsent.svelte';
  import Icon from './lib/Icon.svelte';
  import MenuHost from './lib/ui/MenuHost.svelte';
  import Toasts from './lib/ui/Toasts.svelte';
  import { talk } from './lib/talk.svelte';
  import TalkPlaque from './lib/TalkPlaque.svelte';
  import TalkConsent from './lib/TalkConsent.svelte';
  import Palette from './lib/ui/Palette.svelte';
  import Sheet from './lib/ui/Sheet.svelte';
  import Rename from './lib/ui/Rename.svelte';
  import { botEngine } from './lib/botEngine.svelte';
  import NotifyBind from './lib/ui/NotifyBind.svelte';
  import { notify } from './lib/notify.svelte';
  import { calls, roomSeen } from './lib/botCalls.svelte';
  import { chatKey, marks } from './lib/readMarks.svelte';
  import { watchNotes } from './lib/notesOver';
  import { named } from './lib/device';
  import { rooms } from './lib/rooms.svelte';
  import { roomGone } from './lib/roomPlace';
  import { measureShort, focusLeft, fullHeight, KBD_H, FOCUS_GRACE, LOW_MEDIA } from './lib/viewport.svelte';
  import { fold, readFold, watchFold, inSight } from './lib/fold.svelte';
  import { menu } from './lib/menu.svelte';
  import { watchTips } from './lib/tips';
  import { watchLaunches } from './lib/mode';
  import { oneLine, watchFlowBack } from './lib/flowsLite';
  import Work from './lib/sections/Work.svelte';
  import Inbox from './lib/sections/Inbox.svelte';
  import Models from './lib/sections/Models.svelte';
  import Settings from './lib/sections/Settings.svelte';
  import ChatSection from './lib/sections/ChatSection.svelte';
  import Bots from './lib/sections/Bots.svelte';
  let palette = $state(false);
  /** The words of a phone's bar: one line while every one of them fits its button whole, else two and a higher bar (app.css, `data-bar`). Asked of the page,
   *  not counted from a width: a scheme, the owner's font and the language each draw them wider or narrower */
  function barLines(nav: HTMLElement) {
    const root = document.documentElement, words = [...nav.querySelectorAll<HTMLElement>('.tb > span:not(.count)')];
    const whole = (w: HTMLElement) => { const g = document.createRange(); g.selectNodeContents(w); return g.getBoundingClientRect().width <= w.getBoundingClientRect().width + .05; };
    const look = () => { if (!nav.getClientRects().length) return; root.removeAttribute('data-bar'); if (!words.every(whole)) root.setAttribute('data-bar', 'two'); };
    const ro = new ResizeObserver(look); for (const el of [nav, ...words]) ro.observe(el); look();
    return { destroy() { ro.disconnect(); root.removeAttribute('data-bar'); } };
  }
  // notification channels: the conversation header shows where it reports to — read once, then the hub says when to re-read
  onMount(() => { void notify.load(); });
  // the hints of the buttons are seen whole at the edge of a column and of a page (lib/tips.ts)
  onMount(() => watchTips());
  // The on-screen keyboard does not shrink 100dvh (iOS) but covers the bottom — under a finger on any width (a phone, a tablet, a
  // phone on its side; a narrow window as before) the app height follows visualViewport while the keyboard is open, the bottom
  // section bar (a phone's) is hidden and the page is held at zero (iOS scrolls it to the focus). Where the window shrinks by
  // itself (Chrome, `interactive-widget=resizes-content`) the visual viewport is as high as the window: no keyboard is seen and
  // nothing shrinks twice. A low screen (`data-short`, viewport.svelte.ts) is measured on the same changes, and so is the keyboard
  // there: `data-kbd` on the root is either keyboard — the one of iOS (`kbd`) and the one that shrank the window
  // (viewport.svelte.ts) — for the rules of a low screen while the owner types (app.css). `kbd` keeps its own meaning: the app
  // follows the visual viewport, a phone's section bar is hidden.
  onMount(() => {
    const vv = window.visualViewport;
    const root = document.documentElement;
    const finger = matchMedia('(max-width: 599px), (pointer: coarse)');
    // a fold (fold.svelte.ts) is read on the same changes of the window, at its height without the keyboard — but for a scroll of the visual
    // viewport (a pan, iOS bringing a field into sight): it changes no fold, and the reading measures twice. An open menu is put at its
    // button again on them: the keyboard that came up for its search covers the lower half of a tabletop, the menu's half (menu.svelte.ts
    // `relayout`)
    const apply = (e?: Event) => {
      let shrunk = measureShort();
      // (whether the screen is low depends on the fold — viewport.svelte.ts `lowScreen` —, and the fold is read at the height the
      // measure found: a fold that came or went is a second measure)
      if (e?.type !== 'scroll') { const span = fold.span; readFold(fullHeight()); if (fold.span !== span) shrunk = measureShort(); menu.relayout(); }
      if (!vv) { root.toggleAttribute('data-kbd', shrunk); return; }
      // When the page is zoomed, visualViewport shrinks without an on-screen keyboard: do not change the layout and do not
      // interfere with scrolling.
      if (vv.scale > 1.05) { root.classList.remove('kbd'); root.removeAttribute('data-kbd'); root.style.removeProperty('--app-h'); return; }
      const h = Math.round(vv.height); const kbd = finger.matches && h < window.innerHeight - KBD_H;
      root.style.setProperty('--app-h', `${h}px`); root.classList.toggle('kbd', kbd); root.toggleAttribute('data-kbd', kbd || shrunk);
      if (kbd && (window.scrollY || vv.offsetTop)) window.scrollTo(0, 0);
      if (kbd || shrunk) seeTyped();
    };
    // A tabletop with the keyboard up: the composer is as high as what is seen and the agent's request over its field scrolls in its place —
    // the field of the composer the owner types in (the message, "your own answer" of a question) is brought into sight in the box that
    // scrolls it, once the halves have given way
    const seeTyped = () => requestAnimationFrame(() => {
      const a = document.activeElement;
      if (fold.span === 'tabletop' && root.hasAttribute('data-kbd') && a instanceof HTMLElement && a.matches('input, textarea') && a.closest('.chat-composer')) inSight(a);
    });
    // The focus comes to a field or leaves it: the low screen is measured again — a window the keyboard made lower counts as the
    // keyboard's only while a field has the focus; once the focus left, after the time the keyboard takes to go down.
    // Only that and the keyboard that shrank the window: the keyboard of iOS has the visual viewport's events, and `kbd` is
    // theirs.
    const refocus = () => { if ((vv?.scale ?? 1) > 1.05) return; let shrunk = measureShort(); const span = fold.span; readFold(fullHeight()); if (fold.span !== span) shrunk = measureShort(); root.toggleAttribute('data-kbd', root.classList.contains('kbd') || shrunk); };
    const unfold = watchFold(fullHeight);
    // A screen folded or unfolded, a mouse connected or taken away: the window keeps its size, no `resize` comes — and whether the
    // screen is low depends on both (a screen on its side under a finger is low to 680 px unless a fold divides it —
    // viewport.svelte.ts `lowScreen`): measured again. (`watchFold` above listens to the fold first: its reading stands by then.)
    const lowMedia = LOW_MEDIA.map((q) => { try { return matchMedia(q); } catch { return null; } });
    const remeasure = () => apply();
    for (const q of lowMedia) q?.addEventListener?.('change', remeasure);
    //  …and the screen turned: "the device lies on its side" is read from the screen's numbers, and a browser may give the window its
    // new size before the screen its new numbers
    const turned = window.screen?.orientation; turned?.addEventListener?.('change', remeasure);
    let later: ReturnType<typeof setTimeout> | undefined;
    const onLeave = () => { focusLeft(); clearTimeout(later); later = setTimeout(refocus, FOCUS_GRACE + 50); };
    vv?.addEventListener('resize', apply); vv?.addEventListener('scroll', apply); window.addEventListener('resize', apply);
    document.addEventListener('focusin', refocus); document.addEventListener('focusout', onLeave); apply();
    return () => { unfold(); for (const q of lowMedia) q?.removeEventListener?.('change', remeasure); turned?.removeEventListener?.('change', remeasure); vv?.removeEventListener('resize', apply); vv?.removeEventListener('scroll', apply); window.removeEventListener('resize', apply); document.removeEventListener('focusin', refocus); document.removeEventListener('focusout', onLeave); clearTimeout(later); root.classList.remove('kbd'); root.removeAttribute('data-kbd'); root.style.removeProperty('--app-h'); root.removeAttribute('data-short'); };
  });
  let sheet = $state(false);
  // the section of bots has a panel — the list of bots — in its first place only; the bot's views stand in its main area and beside
  // the conversation there, not in the inspector's column
  const inBots = $derived(ui.section === 'routines' && ui.botsTab === 'bots');
  const withPanel = $derived(ui.section === 'work' || ui.section === 'chat' || inBots);
  // the badge of "Inbox": the conversations that wait for a decision and the bots' questions
  const waiting = $derived(data.waitingCount);
  // the bot calls the owner while the app is open — the tree's moves of the bots' conversations against what was read of them
  // (botCalls.svelte.ts): a notification in the app, a mark on the conversation's line until it is opened
  $effect(() => { calls.watch(); });
  // …and the number of the calls not opened yet on "Bots" of the rail and of a phone's tab bar, as "Inbox" have theirs
  const called = $derived(calls.count);
  // in how many chats there is something the owner has not read, on any of his devices — at "Workspaces", "Chat" and "Bots" (there with the chats a bot calls from, each once)
  const botsNew = $derived(marks.on ? new Set([...marks.bots, ...Object.values(calls.marked).map((m) => chatKey(m.ws, m.conv))]).size : called);
  const news = $derived<Partial<Record<string, number>>>({ work: marks.work.length, chat: marks.chat.length, routines: botsNew });
  /** what a number says, for a hover and for a reader of the screen */
  const newsWords = (id: string) => [id === 'routines' && called ? t('rq.call.railMark', { n: called }) : '', id !== 'routines' || botsNew > called ? tn('rd.chats', news[id] ?? 0) : ''].filter(Boolean).join(' · ');
  // …what was read without a network goes as soon as the service is there; while there is no hub to say what is new, it is asked for
  $effect(() => { if (data.knows('read_marks') === true) untrack(() => marks.send()); });
  // …and the notifications whose thing is over go from this device (notesOver.ts); an answer to a request says which device it came from
  $effect(() => { const on = data.knows('read_marks') === true; named.on = on; if (on) return untrack(watchNotes); });
  $effect(() => { if (data.knows('read_marks') !== true) return; const back = () => { if (document.visibilityState === 'visible') void marks.ask(); }; document.addEventListener('visibilitychange', back); return () => document.removeEventListener('visibilitychange', back); });
  $effect(() => {
    if (data.hubLive || data.knows('read_marks') !== true) return;
    const ask = () => { if (document.visibilityState === 'visible') void marks.ask(); }, first = setTimeout(ask, 3000), h = setInterval(ask, 10000); return () => { clearTimeout(first); clearInterval(h); };
  });
  // the browser's Back to a place of the workflows from another part of the app — a chat opened from a step (flowsLite.ts)
  onMount(() => watchFlowBack(ui));
  // the messages to the rooms of the bots (outbox.ts): what waits goes at the start of the app and whenever the hub is there, for the first time or again: a service
  // that was restarted is not the network's business, and no `online` comes. One refused because its room is gone leaves with the others of that room: the owner is
  // told, and has the words of them
  const roomsGone = async () => { for (const { room, texts } of await takeGone().catch(() => [])) roomGone(room, texts); };
  onMount(() => {
    roomsTold.sent = (n) => toast(t('outbox.sent', { n }), 'info');
    // (a refusal stands under its message in the room; while another screen is there, it is said here)
    roomsTold.refused = (it, e) => { if ((e as { why?: string }).why === 'gone') void roomsGone(); else unsent.tell(it.room!.id, e); };
    void roomsGone(); void againFull();
  });
  $effect(() => { if (data.knows('room_files') === true) untrack(() => void unsent.begin()); }); $effect(() => unsent.seen());
  // the files in the fields of the chats, and the messages that wait for them (chatFiles.svelte.ts): they go on once the tree says which chats there are
  $effect(() => { if (data.knows('chat_files') === true && data.ws && !data.wsOffline && data.botsLoaded) untrack(() => { begin(); chatsOnly(); }); });
  /** what was written with no network goes out: the messages to the rooms and to the chats (of a chat whether it is drawn now or not) */
  const sendWaiting = () => { marks.send(); void flushRooms(); wake(); void flushOutbox(() => toast(t('outbox.sent', { n: 1 }), 'info')).then(n => { wake(); if (n) data.loadWs(); }); };
  // …when the hub is on the line, and again as a workspace comes up: what was written to it while it was down
  const up = $derived(data.hubLive ? data.projects.filter(p => p.reachable).map(p => p.name).join('\n') : null);
  $effect(() => { if (up !== null) untrack(sendWaiting); });
  /** What a room has to say while the app is on the screen — then the device shows no notification (sw-extra.js) —: its words and the way there, unless the room itself is there. One of a room at a time;
   *  what waits for the owner stays until he closes it */
  const roomToast = new Map<string, number>();
  function roomPush(d: { kind?: string; title?: unknown; body?: unknown; room?: unknown }) {
    const room = typeof d.room === 'string' ? d.room : ''; if (!room || document.visibilityState !== 'visible' || roomSeen(room)) return;
    const was = roomToast.get(room); if (was !== undefined) toasts.drop(was);
    // (what waits for him is told by its title: why, and what can be done, stands in the room; an answer — by its beginning: on a phone the words have a narrow column beside the button)
    const said = d.kind === 'room_ask' ? '' : oneLine(d.body, 101), short = said.length > 100 ? `${said.slice(0, 100).replace(/\s+\S*$/, '')}…` : said;
    roomToast.set(room, toast([oneLine(d.title, 160), short].filter(Boolean).join('. '), 'info', { label: t('rq.call.open'), run: () => ui.openRoom(room) }, d.kind === 'room_ask'));
  }
  onMount(() => {
    prefs.apply(); data.loadHealth(); ui.loadLayout(); data.loadAccounts();
    // workspace bots: the tree, "Inbox" and a worker's conversation show whose a session is
    void data.loadBots();
    // the Desktop language (the core appearance) is the
    // default for "auto"
    api.desktopSettings().then(s => lang.setDesktop(s?.appearance?.language)).catch(() => {});
    const h = setInterval(() => data.loadHealth(), 30000);
    // UI freshness: a long-lived tab (phone) otherwise shows an old build for weeks
    data.checkUiFresh(); const f = setInterval(() => data.checkUiFresh(), 300000);
    data.loadLimits();   // spending limits: the composer bar is computed from the hub snapshot
    data.loadBrowser();   // dev server preview: per-workspace flags so the tab appears only for enabled ones
    const vis = () => { if (document.visibilityState === 'visible') data.checkUiFresh(); }; document.addEventListener('visibilitychange', vis);
    // install as an app: Chrome gives beforeinstallprompt, we defer it until the button in Settings
    const bip = (e: Event) => { e.preventDefault(); data.installPrompt = e as Event & { prompt: () => Promise<void> }; }; window.addEventListener('beforeinstallprompt', bip);
    const inst = () => { data.installPrompt = null; data.installed = true; }; window.addEventListener('appinstalled', inst);
    // persistent storage (the conversation cache and tree snapshot are not purged), outbox without a
    // network, worker messages
    if (data.installed) data.persistStorage();
    window.addEventListener('online', sendWaiting);
    const swMsg = (e: MessageEvent) => {
      const m = e.data as { kind?: string; url?: string; data?: { project?: string; id?: string; kind?: string; bot?: string; tag?: string; title?: string; body?: string; room?: string }; sent?: number } | null; if (!m) return;
      // a push of a bot's question names its task in its address: the address decides — and so it does of a workflow's and of a room's: a bot's request for leave in a
      // room carries its chat too, for the buttons
      if (m.kind === 'open' && m.url && /[?&](item|room|flow)=/.test(m.url)) ui.applyUrl(location.origin + m.url);
      else if (m.kind === 'open' && m.data?.project && m.data?.id) ui.openPushed(m.data.project, m.data.id);
      else if (m.kind === 'open' && m.url) ui.applyUrl(location.origin + m.url);
      else if (m.kind === 'outbox') { if (m.sent) { toast(t('outbox.sent', { n: m.sent }), 'info'); data.loadWs(); } outboxVersion.bump(); void roomsGone(); }
      else if (m.kind === 'permission-answered') data.loadInbox();
      // a push the worker hands every window (sw-extra.js `handlePush`): a bot's call is marked by it, a hidden tab too
      else if (m.kind === 'push' && m.data?.kind === 'bot_notify') calls.pushed(m.data);
      else if (m.kind === 'push' && (m.data?.kind === 'room' || m.data?.kind === 'room_ask')) roomPush(m.data);
    };
    // a shortcut used while the app is open — a place in "Agents" is applied in this window, the shortcut of the
    // Desktop opens the Desktop; the remembered mode is not touched
    watchLaunches((u) => { if (u.pathname.startsWith('/agents/')) ui.applyUrl(u.href); else if (u.pathname === '/' && u.searchParams.get('src') === 'shortcut') location.assign(u.href); });
    navigator.serviceWorker?.addEventListener('message', swMsg); try { navigator.serviceWorker?.startMessages(); } catch {}   // without startMessages the worker message queue does not open
    // the browser has a push subscription but the server does not know it (re-subscription, database cleanup) —
    // register anew
    navigator.serviceWorker?.ready.then(reg => reg.pushManager.getSubscription()).then(async sub => {
      if (!sub) return; const info = await agents.pushInfo();
      if (!info.subscriptions.some(s => s.endpoint === sub.endpoint)) { const j = sub.toJSON(); await agents.pushSubscribe({ endpoint: sub.endpoint, keys: { p256dh: j.keys?.p256dh ?? '', auth: j.keys?.auth ?? '' }, ua: navigator.userAgent.replace(/\(.*?\)/g, '').replace(/\s+/g, ' ').trim().slice(0, 100) }); }
    }).catch(() => {});
    if (ui.shareId) { const sid = ui.shareId; ui.shareId = null; agents.shareTake(sid).then(sh => { data.pendingShare = { text: [sh.title, sh.text, sh.url].filter(Boolean).join('\n'), files: sh.files ?? [] }; if (!ui.sel || ui.section !== 'work') toast(t('share.pick'), 'info'); else ui.view = 'thread'; }).catch(() => toast(t('share.gone'), 'bad')); }
    return () => { clearInterval(h); clearInterval(f); document.removeEventListener('visibilitychange', vis); window.removeEventListener('beforeinstallprompt', bip); window.removeEventListener('appinstalled', inst); window.removeEventListener('online', sendWaiting); navigator.serviceWorker?.removeEventListener('message', swMsg); };
  });
  // section data polling
  $effect(() => {
    const s = ui.section; const timers: ReturnType<typeof setInterval>[] = [];
    if (s === 'work' || s === 'inbox' || s === 'chat') {
      // the hub pushes the tree; polling every 5 s — only while the hub is not connected
      const refresh = () => data.loadWs().then(() => { if (!data.wsError) ui.prune(); });
      data.connectHub(); if (!data.hubLive) refresh(); timers.push(setInterval(() => { if (!data.hubLive && !data.wsLoading) refresh(); }, 5000));
    }
    // "Inbox" and "Chat": with the hub the data arrives by push (inbox / chat / the chats signal), polling every 5 s — only
    // without the hub
    if (s === 'inbox') { if (!data.hubLive || !data.hubInbox) data.loadInbox(); timers.push(setInterval(() => { if (!data.hubLive && !data.inboxLoading) data.loadInbox(); }, 5000)); }
    if (s === 'chat') { if (data.hubLive && data.hubChat) data.loadChats(); else data.loadChat(); timers.push(setInterval(() => { if (!data.hubLive && !data.chatLoading) data.loadChat(); }, 5000)); }
    // the section of bots: the list every 10 s, the live state from the tree the hub keeps fresh — and without the hub, the tree,
    // the copies of the bots' tasks and the records of the host's inbox of the bots shown every 10 s too (the hub says when a copy
    // or a record changed; without it a record that failed at the service would stand as one that waits); its two other places —
    // the routines, runs, templates and skills as before
    if (s === 'routines') {
      // …and "Inbox", for the bots' questions count in a bot's state (the hub greets a socket with them and sends them anew)
      // (whether a reading of "Inbox" is on its way is looked at, not followed: the effect would run again at its every end)
      data.connectHub(); if (!data.hubLive) { data.loadWs(); untrack(() => { if (!data.inboxLoading) void data.loadInbox(); }); } data.loadAccounts(); void data.loadBots();
      timers.push(setInterval(() => { if (!data.botsLoading) void data.loadBots(); if (!data.hubLive && !data.wsLoading) data.loadWs(); if (!data.hubLive) { data.refreshBotItems(); data.refreshBotInbox(); if (!data.inboxLoading) data.loadInbox(); if (ui.botsTab === 'bots' && data.knows('bot_rooms') === true) void rooms.read(); } }, 10000));
      // (the workflows read their own: flow/open.svelte.ts)
      if (ui.botsTab !== 'bots' && ui.botsTab !== 'flows') { data.loadRoutines(); timers.push(setInterval(() => { if (!data.routinesLoading) data.loadRoutines(); }, 10000)); }
    }
    if (s === 'models') { data.loadModels(ui.period); timers.push(setInterval(() => { if (!data.modelsLoading) data.loadModels(ui.period); }, 60000)); }
    if (s === 'settings') { data.loadAccounts(); data.loadWs(); }
    return () => timers.forEach(clearInterval);
  });
  $effect(() => { ui.persist(); ui.saveLayout(); });
  // a session tagged by a bot the app has not heard of (made on another device), or by one it knows and not named by its
  // record (a conversation opened there, should the hub's signal be lost): the list of bots is read again
  $effect(() => { void data.ws; untrack(() => data.maybeReloadBots()); });
  // a conversation a push opened that "Work" has nothing to show of (a bot's, its workspace stopped): decided once the tree, the
  // bots and the service's features are read (state.svelte.ts `wantConv`)
  $effect(() => { void data.ws; void data.wsOffline; void data.health; void data.botsLoaded; untrack(() => ui.resolveWant()); });
  // a conversation a bot's record names and the tree does not have: when it was first seen so, and whether it is lost; and the
  // badge of the app's icon, which counts the bots' conversations whose budget holds their events (the tree says so)
  $effect(() => { void data.ws; void data.bots; untrack(() => { data.watchThreads(); data.syncBadge(); }); });
  $effect(() => { const m = matchMedia('(max-width: 1099px)'); const f = () => { if (m.matches) ui.inspector = false; }; m.addEventListener('change', f); return () => m.removeEventListener('change', f); });
  // a fold: the inspector does not stand beside the conversation — the screen folded, it is shut as on a narrow screen; opened again, it
  // takes the right page of a book (app.css)
  $effect(() => { if (fold.span) untrack(() => { ui.inspector = false; }); });
  function keys(e: KeyboardEvent) {
    if ((e.ctrlKey || e.metaKey) && e.key.toLowerCase() === 'k') { e.preventDefault(); sheet = false; palette = !palette; return; }
    if (e.key === 'Escape') { palette = false; sheet = false; if (ui.popen) ui.popen = false; }
  }
</script>

<svelte:window onkeydown={keys} />

{#snippet newsMark(id: string)}{#if news[id]}<span class="count {id === 'routines' && called ? 'call-n' : 'fresh-n'}" data-news={id} data-called={id === 'routines' && called ? called : undefined} title={newsWords(id)}>{news[id]}</span>{/if}{/snippet}

<div class="app" class:insp={ui.inspector && ui.section === 'work'} class:nopanel={!withPanel} class:popen={ui.popen} style={ui.sideW && !ui.isNarrow ? `--insp-w: ${ui.sideW}px` : undefined}>
  <nav class="rail" aria-label={t('nav.sections')}>
    <img class="logo" src="/agents/icon.svg" alt="AgentVerse OS" title="AgentVerse OS · {t('sec.work')}" width="32" height="32" decoding="async" />
    {#each SECTIONS as s (s.id)}
      <button class="nav" class:active={ui.section === s.id} data-tip={s.name} title={s.name} aria-label={s.name} aria-describedby={news[s.id] ? `news-${s.id}` : undefined} aria-current={ui.section === s.id ? 'page' : undefined} onclick={() => { ui.section = s.id; ui.popen = false; }}><Icon name={s.icon} size="l" />{#if s.id === 'inbox' && waiting}<span class="count warn">{waiting}</span>{/if}{@render newsMark(s.id)}</button>
    {/each}
    <div class="bottom">
      <button class="nav" data-tip={prefs.effective === 'dark' ? t('set.light') : t('set.dark')} title={prefs.effective === 'dark' ? t('set.light') : t('set.dark')} aria-label={prefs.effective === 'dark' ? t('set.light') : t('set.dark')} onclick={() => prefs.toggleTheme()}><Icon name={prefs.effective === 'dark' ? 'sun' : 'moon'} size="l" /></button>
      <button class="nav" data-tip={t('top.palette')} title={t('top.palette')} aria-label={t('top.palette')} onclick={() => (palette = true)}><Icon name="search" size="l" /></button>
      <span class="health" class:bad={data.health ? !data.health.cloudd : false} title={data.health?.cloudd ? `${t('panel.core')} ok` : `${t('panel.core')}: ${t('api.offline')}`}></span>
    </div>
  </nav>

  {#if ui.section === 'work'}<Work onpalette={() => (palette = true)} />
  {:else if ui.section === 'inbox'}<Inbox />
  {:else if ui.section === 'models'}<Models />
  {:else if ui.section === 'settings'}<Settings />
  {:else if ui.section === 'routines'}<Bots />
  {:else}<ChatSection />{/if}

  <div class="scrim" onclick={() => (ui.popen = false)} role="presentation"></div>
  <nav class="tabbar" use:barLines aria-label={t('nav.sections')}>
    {#each SECTIONS.filter(s => !['models', 'settings'].includes(s.id)) as s (s.id)}
      <button class="tb" class:active={ui.section === s.id} aria-current={ui.section === s.id ? 'page' : undefined} aria-label={s.tab && s.tab !== s.name ? s.name : undefined} aria-describedby={news[s.id] ? `news-${s.id}` : undefined} onclick={() => { ui.section = s.id; ui.popen = false; }}><Icon name={s.icon} size="l" /><span>{s.tab ?? s.name}</span>{#if s.id === 'inbox' && waiting}<span class="count warn">{waiting}</span>{/if}{@render newsMark(s.id)}</button>
    {/each}
    <button class="tb" class:active={['models', 'settings'].includes(ui.section)} aria-label={t('sec.more')} aria-haspopup="dialog" aria-expanded={sheet} onclick={() => (sheet = true)}><Icon name="more" size="l" /><span>{t('sec.more')}</span></button>
  </nav>
</div>
{#if data.uiStale}<div class="upd-banner" role="status"><span>{t('upd.banner')}</span><button class="sm primary" onclick={hardReload}>{t('upd.reload')}</button><button class="icon xs ghost" aria-label={t('common.close')} onclick={() => (data.uiStale = false)}>×</button></div>{/if}
<!-- what the numbers of the rail and of the tab bar say, for a reader of the screen: the buttons keep their names, this is their description -->
{#each SECTIONS as s (s.id)}{#if news[s.id]}<span id="news-{s.id}" hidden>{newsWords(s.id)}</span>{/if}{/each}
<MenuHost />
<Toasts />
<!-- a conversation by voice: over the app while its strip is not in sight; the question before the first one -->
{#if talk.phase !== 'off' && talk.unseen}<TalkPlaque />{/if}
{#if talk.asking}<TalkConsent />{/if}
{#if palette}<Palette onclose={() => (palette = false)} />{/if}
{#if sheet}<Sheet onclose={() => (sheet = false)} onpalette={() => (palette = true)} />{/if}
{#if ui.rename}<Rename r={ui.rename} onclose={() => (ui.rename = null)} />{/if}
{#if ui.engineAsk && botEngine.part}<botEngine.part.Ask ask={ui.engineAsk} onclose={() => (ui.engineAsk = null)} />{/if}
{#if notify.target}<NotifyBind target={notify.target} onclose={() => notify.close()} />{/if}
