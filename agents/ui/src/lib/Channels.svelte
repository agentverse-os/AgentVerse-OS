<!-- Settings → Notifications → "Channels": Telegram, Slack, Discord, a plain webhook. A secret (a bot token, a webhook address) is typed here and never shown again
     — the card keeps the bot's name, the chat, the host and a tail. A channel says nothing until it is bound; the bindings are made from a conversation, a workspace
     or a routine and listed here. In a private chat with a bot of Telegram the bots answer the owner — the form connects it in three steps (the key, the code that
     goes by itself, who answers), the card has "Bots answer here" with the same list, and what does not let the bot hear him. Only for a service that names
     `bot_messengers`: over one of before all of it is as it was. A channel that is bound to a group — there the bots answer nobody — moves into the private chat by
     one press here and "Start" there: the same link and code, with the key the server has. The same dialogue in Slack, in an app of the owner's own (`slack_app`,
     for a service that names `bot_slack`): a link makes the app, its two keys are checked as they are pasted, a code says who he is, and he picks who answers; the
     card says what is wrong and has "Replace the keys"; of an app made anew it names the channels of the former one, where nobody hears him any more. The two
     channels of Slack that only send are what they were. -->
<script lang="ts">
  import { agents, type NotifyBinding, type NotifyChannel, type NotifyKind, type NotifyLogRow } from './api';
  import { notify, kindName, kindIcon } from './notify.svelte';
  import { data, titleOf } from './state.svelte';
  import { menu, type MenuItem } from './menu.svelte';
  import { toast } from './toast.svelte';
  import { t, fmt } from './i18n';
  import { onMount, untrack } from 'svelte';
  import Icon from './Icon.svelte';
  import MessengerBots from './MessengerBots.svelte';
  import { inSlack, messengersOn, silentWords, slackOn, talkable } from './messengers.svelte';

  const msg = (e: unknown) => (e instanceof Error ? e.message : String(e));
  onMount(() => { void notify.load(); });
  // (a topic is made, a bot falls silent while the owner looks at it — and the app may have been opened right here, where nobody else asks for the hub)
  $effect(() => { if (messengersOn()) untrack(() => data.connectHub()); });

  // ---- a new channel ----
  type Draft = { kind: NotifyKind; name: string; url: string; token: string; slackChannel: string; internal: boolean; signed: boolean; protect: boolean; buttons: boolean;
    /** Telegram: the handshake — the token checked, the code to send, the chat it came from */
    pending: string; bot: string; code: string; chat: string; chatType: string; notFound: boolean; /** …and who answers there */ bots: string[];
    /** Slack: the second key; the workspace the first one is of; the link into the private messages with the app; what stands in the way of the code */ appToken: string; team: string; open: string; trouble: string };
  const blank = (kind: NotifyKind): Draft => ({ kind, name: '', url: '', token: '', slackChannel: '', internal: false, signed: true, protect: true, buttons: false, pending: '', bot: '', code: '', chat: '', chatType: '', notFound: false, bots: [], appToken: '', team: '', open: '', trouble: '' });
  let draft = $state<Draft | null>(null);
  let busy = $state(false);
  let err = $state('');
  /** The signing key of a webhook just made: shown once */
  let shownKey = $state<{ name: string; key: string } | null>(null);
  const kindTitle = (k: NotifyKind) => (k === 'slack_app' ? t('msgr.sl.kind') : k === 'slack' ? t('ntf.kSlackHook') : k === 'slack_bot' ? t('ntf.kSlackBot') : k === 'webhook' ? t('ntf.kWebhook') : kindName(k));
  function addMenu(el: HTMLElement) {
    menu.show(el, (['telegram', ...(slackOn() ? ['slack_app'] : []), 'slack', 'slack_bot', 'discord', 'webhook'] as NotifyKind[]).map(k => ({ icon: kindIcon(k), label: kindTitle(k), on: () => { draft = blank(k); err = ''; shownKey = null; if (k === 'slack_app') void slackLink(); } })));
  }
  // ---- Slack: an app of his own ----
  /** the link that makes it, everything filled in; the service knows what the app is to be */
  let appLink = $state('');
  async function slackLink() { try { appLink = (await agents.notifySlackApp()).link; } catch (e) { err = msg(e); } }
  /** One key, checked at once: the bot's brings the workspace, then the app's brings the code */
  async function slackKey(which: 'bot' | 'app') {
    const d = draft; if (!d || busy) return; busy = true; err = '';
    try { const r = await agents.notifySlackBegin(which === 'bot' ? { token: d.token.trim() } : { pending: d.pending, app_token: d.appToken.trim() }); d.pending = r.pending; d.team = r.team; if (r.code) { d.code = r.code; d.open = r.open ?? ''; } }
    catch (e) { slackOver(e); } finally { busy = false; }
  }
  /** a refusal is told; one that says the keys were given too long ago begins the form anew */
  function slackOver(e: unknown) { err = msg(e); if ((e as { status?: number })?.status === 410) slackAnew(); }
  /** …and so does he, while nobody knows him yet: the key was of another workspace, or the two are of two apps */
  function slackAnew() { if (draft) { draft.pending = draft.team = draft.code = draft.open = draft.token = draft.appToken = draft.trouble = ''; draft.notFound = false; } }
  function slackFound(r: { found: boolean; error?: string | null; silent?: NotifyChannel['silent'] }, pressed = false) { if (!draft) return; draft.trouble = r.error ?? silentWords({ kind: 'slack_app', silent: r.silent }); draft.notFound = pressed && !r.found; if (r.found) { draft.chat = draft.team; err = ''; if (!draft.name.trim()) draft.name = draft.team; } }
  async function slackFind() {
    if (!draft?.code || busy) return; busy = true; err = '';
    try { slackFound(await agents.notifySlackFind(draft.pending), true); } catch (e) { slackOver(e); } finally { busy = false; }
  }
  async function tgCheck() {
    if (!draft || busy) return; busy = true; err = '';
    try { const r = await agents.notifyTgBegin(draft.token.trim()); draft.pending = r.pending; draft.bot = r.bot; draft.code = r.code; draft.chat = ''; draft.notFound = false; }
    catch (e) { err = msg(e); } finally { busy = false; }
  }
  async function tgFind() {
    if (!draft?.pending || busy) return; busy = true; err = '';
    try { const r = await agents.notifyTgFind(draft.pending); draft.notFound = !r.found; if (r.found) { draft.chat = r.chat_title ?? ''; draft.chatType = r.chat_type ?? 'private'; if (!draft.name.trim()) draft.name = draft.chat; } }
    catch (e) { err = msg(e); } finally { busy = false; }
  }
  //  the code goes by itself with "Open": while the form waits for it the service is asked every two seconds. A look that did not go says nothing — the button is
  // there for a page that has lost its network …and so it is while a channel of a group goes into his private chat
  let moving = $state<{ id: string; pending: string; bot: string; code: string; trouble: string } | null>(null);
  const LOOK = 2_000;
  const inApp = $derived(draft?.kind === 'slack_app' && !!draft.code && !draft.chat);
  const waits = $derived(inApp || (messengersOn() && draft?.kind === 'telegram' && !!draft.pending && !draft.chat) ? draft!.pending : (moving?.pending ?? ''));
  $effect(() => {
    const p = waits; if (!p) return;
    let asked = false;
    const h = setInterval(async () => {
      if (asked || busy || document.visibilityState === 'hidden') return; asked = true;
      try { if (inApp) { const r = await agents.notifySlackFind(p); if (draft?.pending === p && !draft.chat) slackFound(r); return; } const r = await agents.notifyTgFind(p); if (moving?.pending === p) await movedNow(r); else if (r.found && draft?.pending === p && !draft.chat) found(r); } catch (e) { if (moving?.pending === p && isStale(e)) moving = null; else if (inApp && draft?.pending === p && (e as { status?: number })?.status === 410) slackOver(e); } finally { asked = false; }
    }, LOOK);
    return () => clearInterval(h);
  });
  function found(r: { chat_title?: string; chat_type?: string }) { if (!draft) return; draft.chat = r.chat_title || draft.bot; draft.chatType = r.chat_type ?? 'private'; draft.notFound = false; err = ''; if (!draft.name.trim()) draft.name = draft.chat; }
  // ---- a channel of a group goes into his private chat ----
  let asksMove = $state('');
  /** the code is over: there is nothing to wait for any more */
  const isStale = (e: unknown) => (e as { status?: number })?.status === 400;
  async function toPrivate(c: NotifyChannel) {
    if (asksMove) return; asksMove = c.id;
    // (the chat opens within the press; where a browser does not let it, the link stands in the card)
    try { const r = await agents.notifyChannelPrivate(c.id); moving = { id: c.id, ...r, trouble: '' }; window.open(deepLink(r), '_blank', 'noopener'); } catch (e) { toast(msg(e), 'bad'); void notify.load(); } finally { asksMove = ''; }
  }
  async function movedNow(r: { found: boolean; error?: string | null }) {
    if (!moving) return; if (!r.found) { moving.trouble = r.error ?? ''; return; }
    moving = null; await notify.load(); toast(t('msgr.moved'), 'info');
  }
  /** the chat with the bot, the code in it: Telegram sends it at "Start" */
  const deepLink = (d: { bot: string; code: string }) => `https://t.me/${encodeURIComponent(d.bot.replace(/^@/, ''))}?start=${encodeURIComponent(d.code)}`;
  const mayTalk = $derived(messengersOn() && draft?.kind === 'telegram' && !!draft.chat && draft.chatType === 'private');
  const flipDraft = (bot: string, to: boolean) => { if (draft) draft.bots = to ? [...draft.bots, bot] : draft.bots.filter((x) => x !== bot); };
  const ready = $derived(!!draft && (draft.kind === 'telegram' || draft.kind === 'slack_app' ? !!draft.chat : draft.kind === 'slack_bot' ? !!draft.token.trim() && !!draft.slackChannel.trim() : !!draft.url.trim()));
  async function save() {
    const d = draft; if (!d || !ready || busy) return; busy = true; err = '';
    try {
      const body: Record<string, unknown> = { kind: d.kind, name: d.name.trim() };
      if (d.kind === 'telegram') Object.assign(body, { pending: d.pending, protect: d.protect, buttons: d.buttons, ...(mayTalk && d.bots.length ? { talk: true, bots: d.bots } : {}) });
      else if (d.kind === 'slack_app') Object.assign(body, { pending: d.pending, talk: true, bots: d.bots });
      else if (d.kind === 'slack_bot') Object.assign(body, { token: d.token.trim(), slack_channel: d.slackChannel.trim() });
      else Object.assign(body, { url: d.url.trim(), ...(d.kind === 'webhook' ? { internal: d.internal, signed: d.signed } : {}) });
      const c = await agents.notifyChannelCreate(body);
      draft = null;
      if (c.signing_key) shownKey = { name: c.name, key: c.signing_key };
      await notify.load();
      await test(c);
    } catch (e) { err = msg(e); } finally { busy = false; }
  }

  // ---- the channels ----
  let testing = $state('');
  async function test(c: NotifyChannel) {
    if (testing) return; testing = c.id;
    try { const r = await agents.notifyChannelTest(c.id); if (r.ok) toast(t('ntf.testOk', { name: c.name }), 'info'); else toast(t('ntf.testFail', { e: r.error ?? '' }), 'bad'); }
    catch (e) { toast(t('ntf.testFail', { e: msg(e) }), 'bad'); }
    finally { testing = ''; void notify.load(); if (logOf === c.id) void openLog(c, true); }
  }
  async function upd(c: NotifyChannel, patch: Record<string, unknown>) {
    try { await agents.notifyChannelUpdate(c.id, patch); await notify.load(); return true; } catch (e) { toast(msg(e), 'bad'); return false; }
  }
  // ---- who answers there ----
  let flipping = $state('');
  async function flip(c: NotifyChannel, bot: string, to: boolean) {
    if (flipping) return; flipping = `${c.id}/${bot}`;
    try { await agents.notifyChannelBot(c.id, bot, { on: to }); await notify.load(); } catch (e) { toast(msg(e), 'bad'); } finally { flipping = ''; }
  }
  // ---- an app of Slack made anew: the channels of the former one stand there still, and nobody hears him in them ----
  const ROOMS = 6;
  const formerWords = (f: NonNullable<NotifyChannel['former']>) => t(f.card ? 'msgr.sl.formerCard' : 'msgr.sl.former', { card: f.card ?? '', rooms: f.rooms.slice(0, ROOMS).map((r) => `#${r}`).join(', ') + (f.rooms.length > ROOMS ? ' …' : '') });
  async function formerSeen(c: NotifyChannel) { if (flipping) return; flipping = c.id; try { await agents.notifySlackFormer(c.id); await notify.load(); } catch (e) { toast(msg(e), 'bad'); } finally { flipping = ''; } }
  async function flipTalk(c: NotifyChannel) { if (flipping) return; flipping = c.id; try { await upd(c, { talk: !c.talk }); } finally { flipping = ''; } }
  const answers = (c: NotifyChannel) => (id: string) => c.bots?.some((b) => b.bot === id && b.on) === true;
  /** What is being edited in place under a channel: its name, or a secret being replaced — of an app of Slack both keys, or one of them */
  let edit = $state<{ id: string; what: 'name' | 'secret'; value: string; app?: string } | null>(null);
  let saving = $state(false);
  async function saveEdit(c: NotifyChannel) {
    const e = edit, app = e?.app?.trim(); if (!e || saving || !(e.value.trim() || app)) return; saving = true;
    const ok = await upd(c, e.what === 'name' ? { name: e.value.trim() } : inSlack(c) ? { ...(e.value.trim() ? { token: e.value.trim() } : {}), ...(app ? { app_token: app } : {}) } : c.kind === 'slack_bot' ? { token: e.value.trim() } : { url: e.value.trim() });
    saving = false; if (ok) { edit = null; toast(t('ntf.saved'), 'info'); }
  }
  const stand = (c: NotifyChannel) => c.bindings.find(b => b.scope === 'all');
  async function toggleStand(c: NotifyChannel) {
    try { const b = stand(c); if (b) await notify.unbind(b.id); else await notify.bind({ channel: c.id, scope: 'all', away_only: false }); } catch (e) { toast(msg(e), 'bad'); }
  }
  async function unbind(b: NotifyBinding) { try { await notify.unbind(b.id); } catch (e) { toast(msg(e), 'bad'); } }
  async function remove(c: NotifyChannel) {
    if (!window.confirm(t('ntf.removeConfirm', { name: c.name }))) return;
    try { await agents.notifyChannelDelete(c.id); toast(t('ntf.removed'), 'info'); if (logOf === c.id) logOf = ''; await notify.load(); } catch (e) { toast(msg(e), 'bad'); }
  }
  function more(el: HTMLElement, c: NotifyChannel) {
    const items: MenuItem[] = [{ icon: 'edit', label: t('ntf.rename'), on: () => (edit = { id: c.id, what: 'name', value: c.name }) }];
    if (c.kind === 'telegram') items.push({ label: t('ntf.protect'), checked: c.protect, on: () => void upd(c, { protect: !c.protect }) }, { label: t('ntf.buttons'), checked: c.buttons, hint: t('ntf.tgButtonsHint'), on: () => void upd(c, { buttons: !c.buttons }) });
    else if (inSlack(c)) items.push({ icon: 'key', label: t('msgr.sl.replace'), on: () => (edit = { id: c.id, what: 'secret', value: '', app: '' }) }, ...(c.page ? [{ icon: 'globe', label: t('msgr.sl.page'), on: () => { window.open(c.page, '_blank', 'noopener'); } }] : []));
    else items.push({ icon: 'key', label: c.kind === 'slack_bot' ? t('ntf.replaceToken') : t('ntf.replace'), on: () => (edit = { id: c.id, what: 'secret', value: '' }) });
    if (c.kind === 'webhook') items.push({ label: t('ntf.internal'), checked: c.internal, on: () => void upd(c, { internal: !c.internal }) });
    items.push({ label: t('ntf.system'), checked: !!stand(c), on: () => void toggleStand(c) });
    if (data.projects.length) items.push({ header: true, label: t('ntf.bindWs') }, ...data.projects.map(p => ({ icon: 'grid', label: p.name, checked: c.bindings.some(b => b.scope === 'workspace' && b.project === p.name), on: () => notify.open({ scope: 'workspace', project: p.name, title: p.name }) })));
    items.push({ sep: true }, { icon: 'trash', label: t('ntf.remove'), danger: true, on: () => void remove(c) });
    menu.show(el, items);
  }
  /** Where a channel sends, in words: never the secret itself */
  const target = (c: NotifyChannel) => (c.kind === 'telegram' ? `${c.bot} → ${c.chat_title || '—'}` : inSlack(c) ? `${c.chat_title || '—'} · …${c.tail}` : c.kind === 'slack_bot' ? `${c.slack_channel} · …${c.tail}` : `${c.host}${c.tail ? ` · …${c.tail}` : ''}`);
  function bindingWords(b: NotifyBinding): string {
    const what = b.scope === 'session' ? t('ntf.bSession', { title: data.infoOf({ project: b.project, kind: 'session', id: b.session }) ? titleOf({ project: b.project, kind: 'session', id: b.session }) : b.session.slice(0, 8), project: b.project })
      : b.scope === 'workspace' ? t('ntf.bWorkspace', { project: b.project })
      : b.scope === 'routine' ? t('ntf.bRoutine', { title: data.routines.find(r => r.id === b.routine)?.name ?? b.routine })
      : t('ntf.bAll');
    const marks = [...(b.scope === 'session' && b.when === 'once' ? [t('ntf.once')] : []), ...(b.content === 'brief' ? [t('ntf.cBrief')] : b.content === 'full' ? [t('ntf.cFull')] : []), ...(b.reports ? [t('ntf.reports')] : []), ...(b.away_only ? [t('ntf.away')] : [])];
    return marks.length ? `${what} · ${marks.join(' · ')}` : what;
  }
  const when = (ts: number) => fmt.date(ts * 1000, { day: 'numeric', month: 'short', hour: '2-digit', minute: '2-digit' });
  const eventName = (e: string) => t(({ done: 'ntf.evDone', waiting: 'ntf.evWaiting', error: 'ntf.evError', routine: 'ntf.evRoutine', system: 'ntf.evSystem', report: 'ntf.evReport', share: 'ntf.evShare', test: 'ntf.evTest' } as Record<string, string>)[e] ?? 'ntf.evSystem');
  const statusName = (s: string) => (s === 'sent' ? t('ntf.stSent') : s === 'failed' ? t('ntf.stFailed') : t('ntf.stPending'));

  // ---- the delivery journal of a channel ----
  let logOf = $state('');
  let logRows = $state<NotifyLogRow[]>([]);
  let logBusy = $state(false);
  async function openLog(c: NotifyChannel, keep = false) {
    if (!keep && logOf === c.id) { logOf = ''; return; }
    logOf = c.id; logBusy = true;
    try { logRows = (await agents.notifyChannelLog(c.id)).log; } catch (e) { logRows = []; toast(msg(e), 'bad'); } finally { logBusy = false; }
  }
  async function copy(text: string) { try { await navigator.clipboard?.writeText(text); toast(t('ntf.copied'), 'info'); } catch {} }
</script>

{#snippet code(d: { bot: string; code: string })}
  <div class="ntf-line ntf-send"><code class="ntf-code">/start {d.code}</code><a class="btn sm primary ntf-open" href={deepLink(d)} target="_blank" rel="noopener noreferrer">{t('msgr.open')}</a><button type="button" class="sm ghost" onclick={() => copy(`/start ${d.code}`)}><Icon name="copy" size="s" /> {t('set.copy')}</button></div>
{/snippet}
<!-- one of the numbered steps: done, or its turn has not come yet -->
{#snippet step(n: number, done: boolean, later: boolean, words: string, body: import('svelte').Snippet)}
  <li class="ntf-step" class:done class:later data-step={n}>
    <span class="ntf-no" aria-hidden="true">{#if done}<Icon name="check" size="s" />{:else}{n}{/if}</span>
    <div class="ntf-do"><p>{words}</p>{@render body()}</div>
  </li>
{/snippet}

<div class="card-s fs ntf-card" style="margin-top: 14px">
  <div class="ntf-top"><div><h3>{t('ntf.title')}</h3><p>{t('ntf.hint')}</p></div><button class="sm ntf-add" aria-haspopup="menu" onclick={(e) => addMenu(e.currentTarget)}><Icon name="plus" size="s" /> {t('ntf.add')}</button></div>
  {#if notify.error}<div class="load-error" role="alert"><span>{notify.error}</span><button class="sm" disabled={notify.loading} onclick={() => notify.load()}>{t('sx.retry')}</button></div>{/if}
  {#if !notify.loaded && notify.loading}<p class="muted sm" role="status">{t('common.loading')}</p>{/if}

  {#if shownKey}
    <div class="ntf-key" role="status"><span>{t('ntf.signingKey')}</span><code>{shownKey.key}</code><button class="xs" onclick={() => copy(shownKey!.key)}><Icon name="copy" size="s" /> {t('set.copy')}</button><button class="xs ghost" aria-label={t('ntf.cancel')} onclick={() => (shownKey = null)}><Icon name="x" size="s" /></button></div>
  {/if}

  {#if draft}
    <form class="ntf-new" data-kind={draft.kind} onsubmit={(e) => { e.preventDefault(); void save(); }}>
      <b>{draft.kind === 'telegram' && messengersOn() ? t('msgr.formTitle') : draft.kind === 'slack_app' ? t('msgr.sl.title') : t('ntf.newTitle', { kind: kindTitle(draft.kind) })}</b>
      {#if draft.kind === 'telegram' && messengersOn()}
        <ol class="ntf-steps">
          <li class="ntf-step" class:done={!!draft.bot} data-step="1">
            <span class="ntf-no" aria-hidden="true">{#if draft.bot}<Icon name="check" size="s" />{:else}1{/if}</span>
            <div class="ntf-do"><p>{t('msgr.tg1')}</p>
              <div class="ntf-line"><input class="sm mono ntf-token" type="password" autocomplete="off" aria-label={t('msgr.key')} placeholder="123456789:AA…" bind:value={draft.token} disabled={busy || !!draft.pending} />{#if draft.bot}<span class="ntf-ok ntf-bot">{draft.bot} · {t('msgr.checked')}</span>{:else}<button type="button" class="sm ntf-check-key" disabled={busy || !draft.token.trim()} onclick={tgCheck}>{t('msgr.check')}</button>{/if}</div>
              {#if !draft.bot}<p class="muted xs">{t('msgr.tg1Own')}</p>{/if}</div>
          </li>
          <li class="ntf-step" class:done={!!draft.chat} class:later={!draft.pending} data-step="2">
            <span class="ntf-no" aria-hidden="true">{#if draft.chat}<Icon name="check" size="s" />{:else}2{/if}</span>
            <div class="ntf-do"><p>{t('msgr.tg2')}</p>
              {#if draft.pending && !draft.chat}
                {@render code(draft)}
                <p class="muted xs">{t('msgr.openHint')}</p>
                <div class="ntf-line ntf-wait"><span class="muted sm" role="status">{draft.notFound ? t('ntf.tgNotFound') : t('msgr.waits')}</span><button type="button" class="xs ntf-find" disabled={busy} onclick={tgFind}>{t('msgr.find')}</button></div>
              {:else if draft.chat}<p class="sm ntf-found">{t('ntf.tgFound', { title: draft.chat, type: draft.chatType === 'private' ? t('ntf.tgPrivate') : t('ntf.tgGroup') })}</p>{#if draft.chatType !== 'private'}<p class="sm ntf-warn">{t('ntf.tgGroupWarn')}</p>{/if}{/if}</div>
          </li>
          <li class="ntf-step" class:later={!draft.chat} data-step="3">
            <span class="ntf-no" aria-hidden="true">3</span>
            <div class="ntf-do"><p>{t('msgr.tg3')}</p>
              {#if draft.chat && !mayTalk}<p class="sm ntf-group">{t('msgr.group')}</p>
              {:else if mayTalk}<MessengerBots on={(id) => draft!.bots.includes(id)} disabled={busy} onflip={flipDraft} /><p class="muted xs ntf-through">{t('msgr.where')}{' '}{t('msgr.through')}</p>{/if}</div>
          </li>
        </ol>
        {#if draft.chat}
          <div class="ntf-rules"><p class="muted sm">{t('msgr.rules')}</p>
            <div class="ntf-line"><input class="sm ntf-name" aria-label={t('ntf.name')} placeholder={t('ntf.name')} maxlength="60" bind:value={draft.name} /></div>
            <label class="ntf-check"><input type="checkbox" bind:checked={draft.protect} /> {t('ntf.protect')}</label>
            <label class="ntf-check"><input type="checkbox" bind:checked={draft.buttons} /> {t('ntf.buttons')}</label>
            {#if draft.buttons}<p class="muted xs">{t('ntf.tgButtonsHint')}</p>{/if}</div>
        {/if}
      {:else if draft.kind === 'slack_app'}
        {@const d = draft}
        {#snippet s1()}
          {#if !d.team}<div class="ntf-line"><a class="btn sm primary ntf-open ntf-make" class:off={!appLink} href={appLink || undefined} aria-disabled={!appLink || undefined} target="_blank" rel="noopener noreferrer">{t('msgr.sl.create')}</a></div><p class="muted xs">{t('msgr.sl.1hint')}</p><p class="muted xs ntf-rights">{t('msgr.sl.rights')}</p>{/if}
        {/snippet}
        {#snippet s2()}
          <div class="ntf-line"><input class="sm mono ntf-token" type="password" autocomplete="off" aria-label={t('msgr.sl.key')} placeholder="xoxb-…" bind:value={d.token} disabled={busy || !!d.team} />{#if d.team}<span class="ntf-ok ntf-bot">{d.team} · {t('msgr.checked')}</span>{#if !d.chat}<button type="button" class="sm ghost ntf-other" disabled={busy} onclick={() => { err = ''; slackAnew(); }}>{t('msgr.sl.other')}</button>{/if}{:else}<button type="button" class="sm ntf-check-key" disabled={busy || !d.token.trim()} onclick={() => slackKey('bot')}>{t('msgr.check')}</button>{/if}</div>
          {#if !d.team}<p class="muted xs">{t('msgr.sl.2hint')}</p>{/if}
        {/snippet}
        {#snippet s3()}
          {#if d.team}<div class="ntf-line"><input class="sm mono ntf-app-token" type="password" autocomplete="off" aria-label={t('msgr.sl.appKey')} placeholder="xapp-…" bind:value={d.appToken} disabled={busy || !!d.code} />{#if d.code}<span class="ntf-ok">{t('msgr.checked')}</span>{:else}<button type="button" class="sm ntf-check-app" disabled={busy || !d.appToken.trim()} onclick={() => slackKey('app')}>{t('msgr.check')}</button>{/if}</div>{/if}
        {/snippet}
        {#snippet s4()}
          {#if d.chat}<p class="sm ntf-found">{t('msgr.sl.found', { team: d.team })}</p>
          {:else if d.code}
            <div class="ntf-line ntf-send"><code class="ntf-code">{d.code}</code><a class="btn sm primary ntf-open" href={d.open} target="_blank" rel="noopener noreferrer">{t('msgr.open')}</a><button type="button" class="sm ghost" onclick={() => copy(d.code)}><Icon name="copy" size="s" /> {t('set.copy')}</button></div>
            <p class="muted xs">{t('msgr.sl.4hint')}</p>
            {#if d.trouble}<p class="sm ntf-bad" role="status">{d.trouble}</p>{/if}
            <div class="ntf-line ntf-wait"><span class="muted sm" role="status">{d.notFound ? t('msgr.sl.notFound') : t('msgr.waits')}</span><button type="button" class="xs ntf-find" disabled={busy} onclick={slackFind}>{t('msgr.check')}</button></div>
          {/if}
        {/snippet}
        {#snippet s5()}
          {#if d.chat}<MessengerBots kind="slack_app" on={(id) => d.bots.includes(id)} disabled={busy} onflip={flipDraft} /><p class="muted xs ntf-through">{t('msgr.sl.where')}{' '}{t('msgr.sl.through')}</p>{/if}
        {/snippet}
        <ol class="ntf-steps">
          {@render step(1, !!d.team, false, t('msgr.sl.1'), s1)}
          {@render step(2, !!d.team, false, t('msgr.sl.2'), s2)}
          {@render step(3, !!d.code, !d.team, t('msgr.sl.3'), s3)}
          {@render step(4, !!d.chat, !d.code, t('msgr.sl.4'), s4)}
          {@render step(5, false, !d.chat, t('msgr.sl.5'), s5)}
        </ol>
        {#if d.chat}<div class="ntf-rules"><div class="ntf-line"><input class="sm ntf-name" aria-label={t('ntf.name')} placeholder={t('ntf.name')} maxlength="60" bind:value={draft.name} /></div></div>{/if}
      {:else if draft.kind === 'telegram'}
        <p class="muted sm">{t('ntf.tgStep1')}</p>
        <div class="ntf-line"><input class="sm mono ntf-token" type="password" autocomplete="off" aria-label={t('ntf.tgToken')} placeholder="123456789:AA…" bind:value={draft.token} disabled={busy || !!draft.pending} /><button type="button" class="sm" disabled={busy || !draft.token.trim() || !!draft.pending} onclick={tgCheck}>{t('ntf.tgCheck')}</button>{#if draft.bot}<span class="chip ok ntf-bot">{draft.bot}</span>{/if}</div>
        {#if draft.pending}
          <p class="muted sm">{t('ntf.tgStep2', { bot: draft.bot })}</p>
          <div class="ntf-line"><code class="ntf-code">/start {draft.code}</code><button type="button" class="xs" onclick={() => copy(`/start ${draft!.code}`)}><Icon name="copy" size="s" /> {t('set.copy')}</button><button type="button" class="sm ntf-find" disabled={busy} onclick={tgFind}>{t('ntf.tgFind')}</button></div>
          {#if draft.chat}<p class="sm ntf-found">✓ {t('ntf.tgFound', { title: draft.chat, type: draft.chatType === 'private' ? t('ntf.tgPrivate') : t('ntf.tgGroup') })}</p>{#if draft.chatType !== 'private'}<p class="sm ntf-warn">{t('ntf.tgGroupWarn')}</p>{/if}
          {:else if draft.notFound}<p class="muted sm ntf-notfound">{t('ntf.tgNotFound')}</p>{/if}
        {/if}
        {#if draft.chat}
          <p class="muted sm">{t('ntf.tgStep3')}</p>
          <div class="ntf-line"><input class="sm ntf-name" aria-label={t('ntf.name')} placeholder={t('ntf.name')} maxlength="60" bind:value={draft.name} /></div>
          <label class="ntf-check"><input type="checkbox" bind:checked={draft.protect} /> {t('ntf.protect')}</label>
          <label class="ntf-check"><input type="checkbox" bind:checked={draft.buttons} /> {t('ntf.buttons')}</label>
          {#if draft.buttons}<p class="muted xs">{t('ntf.tgButtonsHint')}</p>{/if}
        {/if}
      {:else if draft.kind === 'slack_bot'}
        <p class="muted sm">{t('ntf.slackBotHint')}</p>
        <div class="ntf-line"><input class="sm mono ntf-token" type="password" autocomplete="off" aria-label={t('ntf.slackToken')} placeholder={t('ntf.slackToken')} bind:value={draft.token} /></div>
        <div class="ntf-line"><input class="sm mono ntf-slack-channel" aria-label={t('ntf.slackChannel')} placeholder={t('ntf.slackChannelPh')} bind:value={draft.slackChannel} /><input class="sm ntf-name" aria-label={t('ntf.name')} placeholder={t('ntf.name')} maxlength="60" bind:value={draft.name} /></div>
      {:else}
        {#if draft.kind === 'slack'}<p class="muted sm">{t('ntf.slackHookHint')}</p>{/if}
        <div class="ntf-line"><input class="sm mono ntf-url" type="password" autocomplete="off" aria-label={t('ntf.url')} placeholder={draft.kind === 'slack' ? 'https://hooks.slack.com/services/…' : draft.kind === 'discord' ? 'https://discord.com/api/webhooks/…' : 'https://…'} bind:value={draft.url} /></div>
        <div class="ntf-line"><input class="sm ntf-name" aria-label={t('ntf.name')} placeholder={t('ntf.name')} maxlength="60" bind:value={draft.name} /></div>
        {#if draft.kind === 'webhook'}
          <label class="ntf-check"><input type="checkbox" bind:checked={draft.internal} /> {t('ntf.internal')}</label>
          <label class="ntf-check"><input type="checkbox" bind:checked={draft.signed} /> {t('ntf.signed')} <span class="muted xs">· {t('ntf.signedHint')}</span></label>
        {/if}
      {/if}
      <p class="muted xs">{t('ntf.secretHint')}</p>
      {#if err}<p class="err ntf-err" role="alert">{err}</p>{/if}
      <div class="ntf-acts"><span class="sp"></span><button type="button" class="sm" disabled={busy} onclick={() => { draft = null; err = ''; }}>{t('ntf.cancel')}</button><button type="submit" class="sm primary ntf-save" disabled={busy || !ready}>{busy ? t('sx.saving') : t('ntf.saveTest')}</button></div>
    </form>
  {/if}

  {#if notify.loaded && !notify.channels.length && !draft}<p class="muted sm ntf-empty">{t('ntf.none')}</p>{/if}
  <div class="ntf-list">
    {#each notify.channels as c (c.id)}
      <div class="ntf-ch" class:off={!c.enabled} data-id={c.id} data-kind={c.kind}>
        <div class="ntf-ch-head">
          <span class="ntf-ch-name"><Icon name={kindIcon(c.kind)} size="s" /> <b>{kindName(c.kind)}</b><span>· {c.name}</span></span>
          <span class="ntf-ch-acts"><button class="switch ntf-switch" class:on={c.enabled} aria-pressed={c.enabled} aria-label={t('ntf.toggle')} title={t('ntf.toggle')} onclick={() => upd(c, { enabled: !c.enabled })}></button><button class="xs ntf-test" disabled={!!testing} onclick={() => test(c)}>{testing === c.id ? t('ntf.testing') : t('ntf.test')}</button><button class="icon xs ghost ntf-more" aria-label={t('ntf.more')} title={t('ntf.more')} aria-haspopup="menu" onclick={(e) => more(e.currentTarget, c)}><Icon name="more" size="s" /></button></span>
        </div>
        <div class="muted sm ntf-ch-target">{target(c)}</div>
        {#if edit?.id === c.id}
          <form class="ntf-line ntf-edit" onsubmit={(e) => { e.preventDefault(); void saveEdit(c); }}>
            <!-- svelte-ignore a11y_autofocus -->
            <input class="sm" class:mono={edit.what === 'secret'} type={edit.what === 'secret' ? 'password' : 'text'} autocomplete="off" autofocus maxlength={edit.what === 'name' ? 60 : 2000} aria-label={edit.what === 'name' ? t('ntf.renamePrompt') : inSlack(c) ? t('msgr.sl.key') : c.kind === 'slack_bot' ? t('ntf.slackToken') : t('ntf.url')} placeholder={edit.what === 'name' ? t('ntf.renamePrompt') : inSlack(c) ? 'xoxb-…' : c.kind === 'slack_bot' ? t('ntf.slackToken') : t('ntf.url')} bind:value={edit.value} />
            {#if inSlack(c) && edit.what === 'secret'}<input class="sm mono ntf-app-token" type="password" autocomplete="off" maxlength="2000" aria-label={t('msgr.sl.appKey')} placeholder="xapp-…" bind:value={edit.app} />{/if}
            <button type="submit" class="xs primary" disabled={saving || !(edit.value.trim() || edit.app?.trim())}>{t('common.save')}</button><button type="button" class="xs" onclick={() => (edit = null)}>{t('ntf.cancel')}</button>
          </form>
          {#if edit.what === 'secret'}<p class="muted xs">{inSlack(c) ? t('msgr.sl.replaceHint') : t('ntf.replaceHint')}</p>{/if}
        {/if}
        {#if messengersOn() && (c.kind === 'telegram' || inSlack(c))}
          {#if silentWords(c)}<p class="sm ntf-warn ntf-silent" role="status" data-silent={c.silent?.why}>{silentWords(c)}</p>{/if}
          {#if inSlack(c) && ['revoked', 'scope', 'off'].includes(c.silent?.why ?? '') && edit?.id !== c.id}<div class="ntf-line ntf-mend">{#if c.silent?.why !== 'off'}<button type="button" class="sm ntf-replace" onclick={() => (edit = { id: c.id, what: 'secret', value: '', app: '' })}>{t('msgr.sl.replace')}</button>{/if}{#if c.page}<a class="btn sm ntf-open ntf-page" href={c.page} target="_blank" rel="noopener noreferrer">{t('msgr.sl.page')}</a>{/if}</div>{/if}
          {#if c.former}<div class="ntf-former" role="status"><p class="sm ntf-warn">{formerWords(c.former)}</p>{#if !c.former.card}<button type="button" class="sm ntf-former-ok" disabled={!!flipping} onclick={() => formerSeen(c)}>{t('msgr.sl.formerOk')}</button>{/if}</div>{/if}
          {#if talkable(c)}
            <div class="ntf-talk" data-talk={c.talk === true}>
              <button type="button" class="ntf-talk-head" role="switch" aria-checked={c.talk === true} disabled={!c.enabled || !!flipping} onclick={() => flipTalk(c)}><span>{t('msgr.here')}</span><span class="switch" class:on={c.talk === true} aria-hidden="true"></span></button>
              {#if c.talk}
                {#if c.topics_error}<p class="sm ntf-bad" role="status">{t('msgr.topicsBad', { e: c.topics_error })}</p>{/if}
                {#if data.bots.length && !c.bots?.some((b) => b.on)}<p class="muted sm">{t('msgr.nobody')}</p>{/if}
                <MessengerBots kind={c.kind} on={answers(c)} there={c.bots} busy={flipping.startsWith(`${c.id}/`) ? flipping.slice(c.id.length + 1) : ''} disabled={!c.enabled} onflip={(b, to) => flip(c, b, to)} />
                <p class="muted xs ntf-through">{t(inSlack(c) ? 'msgr.sl.through' : 'msgr.through')}{#if c.strangers_today}{' '}<span data-strangers={c.strangers_today}>{t('msgr.strangers', { n: c.strangers_today })}</span>{/if}</p>
              {/if}
            </div>
          {:else if c.can_talk === false}
            <div class="ntf-talk ntf-move">
              <p class="sm ntf-group">{t('msgr.group')}</p>
              {#if moving?.id === c.id}{@render code(moving)}<p class="muted xs">{t('msgr.moveHint')}</p><p class="muted sm" role="status">{t('msgr.waits')}</p>{#if moving.trouble}<p class="sm ntf-bad" role="status">{moving.trouble}</p>{/if}
              {:else}<div class="ntf-line"><button type="button" class="sm primary ntf-to-private" disabled={!!asksMove} onclick={() => toPrivate(c)}>{t('msgr.toPrivate')}</button></div><p class="muted xs">{t('msgr.moveHint')}</p>{/if}
            </div>
          {/if}
        {/if}
        <div class="sm ntf-ch-binds" class:muted={!c.bindings.length}>{#if c.bindings.length}<span class="muted">{t('ntf.listens')}</span>{#each c.bindings as b (b.id)}<span class="ntf-bind" data-scope={b.scope}><span>{bindingWords(b)}</span><button class="icon xs ghost ntf-unbind" aria-label={t('ntf.unbind')} title={t('ntf.unbind')} onclick={() => unbind(b)}><Icon name="x" size="s" /></button></span>{/each}{:else}{t(c.talk ? 'msgr.noNotices' : 'ntf.silent')}{/if}</div>
        <div class="muted sm ntf-ch-stat"><span>{t('ntf.sentToday', { n: c.sent_today })}{#if c.last}{' '}· {#if c.last.status === 'failed'}<span class="ntf-bad">{t('ntf.lastFail', { e: c.last.error ?? '' })}</span>{:else}{t('ntf.last', { when: when(c.last.at) })} ✓{/if}{:else}{' '}· {t('ntf.neverSent')}{/if}</span><button class="xs ghost ntf-log-btn" aria-expanded={logOf === c.id} onclick={() => openLog(c)}>{t('ntf.log')} <Icon name="chevD" size="s" /></button></div>
        {#if logOf === c.id}
          <div class="ntf-log" role="list">
            {#if logBusy && !logRows.length}<p class="muted sm" role="status">{t('common.loading')}</p>{:else if !logRows.length}<p class="muted sm">{t('ntf.logEmpty')}</p>{/if}
            {#each logRows as r, i (i)}
              <div class="ntf-log-row" class:failed={r.status === 'failed'} role="listitem"><span class="muted">{when(r.at)}</span><span>{eventName(r.event)}{#if r.files}{' '}· {t('ntf.logFiles', { n: r.files })}{/if}</span><span class="ntf-log-st">{statusName(r.status)}{#if r.tries > 1}{' '}· {t('ntf.logTries', { n: r.tries })}{/if}</span>{#if r.title || r.error}<span class="ntf-log-text">{r.title}{#if r.error}{r.title ? ' — ' : ''}<span class="ntf-bad">{r.error}</span>{/if}</span>{/if}</div>
            {/each}
          </div>
        {/if}
      </div>
    {/each}
  </div>
</div>

<style>
  .ntf-top { display: flex; gap: 12px; align-items: flex-start; justify-content: space-between; }
  .ntf-top > div { display: grid; gap: 4px; min-width: 0; }
  .ntf-top h3 { font-size: 14px; font-weight: 600; }
  .ntf-top p { color: var(--fg-3); font-size: 12.5px; }
  .ntf-add { flex: none; }
  .ntf-list { display: grid; gap: 8px; }
  .ntf-ch, .ntf-new { display: grid; gap: 6px; padding: 10px 12px; border: 1px solid var(--line-1); border-radius: var(--r-2); background: var(--bg-3); min-width: 0; }
  .ntf-ch.off .ntf-ch-name { color: var(--fg-3); }
  .ntf-ch-head { display: flex; gap: 8px; align-items: center; justify-content: space-between; flex-wrap: wrap; }
  .ntf-ch-name { display: inline-flex; gap: 6px; align-items: center; min-width: 0; font-size: 13px; }
  /* the kind of a channel is our own short word and stays whole; the name next to it is the owner's and wraps */
  .ntf-ch-name b, .ntf-ch-name :global(.i) { flex: none; }
  .ntf-ch-name > span { min-width: 0; overflow-wrap: anywhere; }
  .ntf-ch-acts { display: inline-flex; gap: 6px; align-items: center; margin-left: auto; }
  /* names of chats, hosts and the words of a service's refusal are not ours: they wrap wherever they have to */
  .ntf-ch-name, .ntf-ch-target, .ntf-bind > span, .ntf-ch-stat > span, .ntf-log-text, .ntf-err, .ntf-found, .ntf-key code, .ntf-new b { overflow-wrap: anywhere; min-width: 0; }
  .ntf-ch-binds { display: flex; flex-wrap: wrap; gap: 2px 10px; align-items: center; min-width: 0; }
  .ntf-bind { display: inline-flex; align-items: center; gap: 2px; min-width: 0; }
  .ntf-ch-stat { display: flex; gap: 8px; align-items: center; justify-content: space-between; }
  .ntf-bad { color: var(--bad); }
  .ntf-warn { color: var(--warn); }
  .ntf-former { display: grid; gap: 6px; justify-items: start; min-width: 0; }
  .ntf-former p { margin: 0; min-width: 0; overflow-wrap: anywhere; }
  .ntf-found { color: var(--ok); }
  .ntf-line { display: flex; gap: 8px; align-items: center; flex-wrap: wrap; min-width: 0; }
  .ntf-line input { flex: 1 1 220px; min-width: 0; }
  .ntf-code { font-family: var(--mono); font-size: 13px; padding: 4px 8px; border-radius: var(--r-1); background: var(--bg-4); user-select: all; }
  .ntf-check { display: inline-flex; gap: 8px; align-items: center; font-size: 13px; cursor: pointer; flex-wrap: wrap; }
  .ntf-acts { display: flex; gap: 8px; align-items: center; flex-wrap: wrap; }
  .ntf-key { display: flex; gap: 8px; align-items: center; flex-wrap: wrap; padding: 10px 12px; border: 1px solid rgb(var(--accent-rgb) / .35); border-radius: var(--r-2); font-size: 12.5px; }
  .ntf-key code { font-family: var(--mono); user-select: all; }
  /* the three steps of Telegram: a number each, a check when it is done; one whose turn has not come is quiet */
  .ntf-steps { display: grid; gap: 14px; margin: 4px 0 2px; padding: 0; list-style: none; min-width: 0; }
  .ntf-step { display: grid; grid-template-columns: 24px minmax(0, 1fr); gap: 0 10px; min-width: 0; }
  .ntf-no { display: grid; place-items: center; width: 24px; height: 24px; border-radius: 50%; background: var(--bg-4); color: var(--fg-2); font-size: 12px; font-weight: 700; }
  .ntf-step.done .ntf-no { background: var(--ok); color: var(--bg-1); }
  .ntf-do { display: grid; gap: 7px; min-width: 0; }
  .ntf-do > p { margin: 0; overflow-wrap: anywhere; }
  .ntf-do > p:first-child { padding-top: 3px; font-size: 13px; line-height: 1.4; }
  .ntf-step.later .ntf-do > p:first-child { color: var(--fg-3); }
  .ntf-ok { color: var(--ok); font-size: 12.5px; overflow-wrap: anywhere; min-width: 0; }
  .ntf-send .ntf-code { flex: 1 1 170px; min-width: 0; overflow-wrap: anywhere; }
  .ntf-open.off { opacity: .5; pointer-events: none; }
  .ntf-open { display: inline-flex; align-items: center; justify-content: center; text-decoration: none; }
  .ntf-wait { justify-content: space-between; }
  .ntf-rules { display: grid; gap: 7px; justify-items: start; padding-top: 10px; border-top: 1px solid var(--line-1); min-width: 0; }
  .ntf-rules .ntf-line { width: 100%; }
  .ntf-silent, .ntf-group, .ntf-through, .ntf-talk p { margin: 0; overflow-wrap: anywhere; min-width: 0; }
  /* who answers in the chat of a channel */
  .ntf-talk { display: grid; gap: 6px; min-width: 0; padding: 8px 10px; border: 1px solid var(--line-1); border-radius: var(--r-2); background: var(--bg-2); }
  .ntf-to-private { height: auto; min-height: 28px; white-space: normal; }
  .ntf-talk-head { display: flex; align-items: center; justify-content: space-between; gap: 10px; width: 100%; height: auto; min-height: 32px; padding: 2px; border: 0; background: transparent; color: var(--fg-1); font-size: 13px; font-weight: 600; text-align: start; white-space: normal; }
  .ntf-talk-head > span:first-child { min-width: 0; overflow-wrap: anywhere; }
  .ntf-talk-head .switch { pointer-events: none; }
  @media (pointer: coarse) { .ntf-talk-head { min-height: 44px; } .ntf-send .ntf-open, .ntf-send button, .ntf-wait .ntf-find, .ntf-check-key, .ntf-to-private, .ntf-make, .ntf-check-app, .ntf-mend > *, .ntf-former-ok { min-height: 44px; } }
  .ntf-log { display: grid; gap: 4px; max-height: 280px; overflow: auto; padding-top: 4px; border-top: 1px solid var(--line-1); }
  .ntf-log-row { display: grid; grid-template-columns: auto auto 1fr; gap: 2px 10px; font-size: 12px; align-items: baseline; }
  .ntf-log-st { justify-self: end; color: var(--fg-3); }
  .ntf-log-row.failed .ntf-log-st { color: var(--bad); }
  .ntf-log-text { grid-column: 1 / -1; color: var(--fg-2); }
  @media (pointer: coarse) { .ntf-line input, .ntf-acts button, .ntf-add { min-height: 40px; } }
</style>
