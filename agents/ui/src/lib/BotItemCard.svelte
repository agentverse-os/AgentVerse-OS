<!-- The card of a bot's item on the panel "Work" (in the code an item, the owner reads "task"): its title, its state, the
     conversation it belongs to, its links (a worker opens the worker's conversation; an address is a link only when it is
     http(s), it opens in a new tab with no opener and no referrer, and the address itself stands next to its title; a path is
     text), "Done means…", and "Progress" — its events from the workspace, the later ones read after the last the card has
     whenever the copy brings a newer version. A stopped workspace: the card is drawn from the service's copy, and "Progress"
     says the history comes once it runs. The owner's own action is to close it — done or canceled, with a reason or without;
     what the service refuses (404, 400, 409) stands at the card in its words. A number means one item only within one epoch
     of the store: an answer of another epoch closes the card (`data.itemsEpoch`) and nothing of it is shown under this
     number. What the bot wrote is text, never markup. The bot's question, when the task waits for the owner (BotAsk.svelte,
     the same view as in "Inbox"), right under the task's state; an answer that went makes the card the task as the workspace
     has it after it (in progress), a refusal that says the question shown is not the workspace's any more has the card read
     again — a new question comes with its own buttons, none of the old stay under it. The owner's writes — an answer, a close
     — name the epoch of the store the card was opened under; "Progress" tells a question asked and answered. A question asked
     anew while the card is open comes into the same view of it: what the owner types is not made anew under his hands; one
     that went while he typed leaves his words to be seen. The keyboard's focus follows the owner: after an answer or a close
     it is at the task's state, "Close the task…" gives it to "Done" and "Cancel" back; the service's words over the question
     are a live region that is always there. A task that waits says what for — the bot's note as text, the workers by their
     names (their conversations open; one the tree does not have — the first eight characters of its id), until when —, under
     its question when it has one; a wake the day budget holds — till when by the wait's own `retry_at` (without it — after
     midnight by the workspace's clock); its time up, or its wake held, while the workspace does not take a wake — why, and
     where the workspace is in the question's phases, with its start (the question's, when the task asks: one on the card); a
     wait that moved with the task from a conversation before — so ("Progress" tells it: the task was moved after its wait was
     set). "Progress" tells a wait set and over, impersonally, by why it ended. -->
<script lang="ts">
  import { untrack, tick } from 'svelte';
  import { data, ui, msg, when, actions } from './state.svelte';
  import type { Bot, SessionInfo } from './api';
  import { itemsApi, isOpen, statusKey, fieldKey, httpUrl, noteText, lineText, lostWhyKey, STATUSES, type Item, type ItemEvent, type ItemLink, type Items, type ItemStatus, type ItemWait, type Closed } from './botItems';
  import { staleRefusal, pendingOf, setPending, wsPhase, recordedWords, strayAnswers, type WsPhase } from './botAsk.svelte';
  import { itemAnswerWords } from './botInbox';
  import { liveIds, openIds, threadsOf, threadTitle } from './botThreads';
  import { roomCalled } from './roomPlace';
  import { setWords, whyWords, now as nowSec } from './botWaits';
  import { agents } from './api';
  import { endedWords, refusalWords } from './botPause';
  import { toast } from './toast.svelte';
  import { t, tn, locale } from './i18n';
  import Icon from './Icon.svelte';
  import BotAsk from './BotAsk.svelte';
  import BotAskLeft from './BotAskLeft.svelte';
  let { bot, n, copy, running, onback, onconv, onworker }: { bot: Bot; n: number; copy: Items | null; running: boolean; onback: () => void; onconv: (sub: string) => void; onworker: (id: string) => void } = $props();
  const uid = $props.id();
  /** the item as the service's copy has it: what is drawn for a stopped workspace, and the version a newer read follows */
  const fromCopy = $derived(copy ? [...copy.items, ...copy.closed].find(i => i.n === n) ?? null : null);
  /** what the workspace said of it: the item, its events old to new, earlier ones exist that the card cannot have
   *  (`early`), later ones exist (`later`) */
  let detail = $state<{ item: Item; events: ItemEvent[]; early: boolean; later: boolean } | null>(null);
  let reading = $state(false); let readErr = $state('');
  /** the newer of the two: the copy is read again at every write, the card's own read when it opens and follows */
  const item = $derived(detail && fromCopy && fromCopy.version > detail.item.version ? fromCopy : detail?.item ?? fromCopy);
  /** the epoch of the store the card was opened under: what the owner's writes name. (Everything is read before the
   *  condition — Svelte 5.57 keeps what a derived value's last run read.) */
  const epoch = $derived.by(() => { const o = ui.botItem; const id = bot.id; const k = n; return o && o.bot === id && o.n === k ? o.epoch : null; });
  const EVENTS_KEPT = 200;
  /** `said` — the words of a refusal this read follows: a read refused in the very same words (the workspace stopped, its
   *  agentd not answering) says nothing new, and the words stand once, at the question */
  async function read(said = '') {
    reading = true; readErr = '';
    try {
      const r = await itemsApi.one(bot.id, n);
      if (!data.itemsEpoch(bot.id, r.epoch)) return;
      if (!r.item) { readErr = r.supported ? t('item.notFound') : t('item.unsupported'); return; }
      detail = { item: r.item, events: r.events, early: r.more, later: false };
    } catch (e) { if (msg(e) !== said || !detail) readErr = msg(e); }
    finally { reading = false; }
  }
  /** the events after the last the card has, and the item as it is now */
  async function readAfter() {
    const d = detail; if (!d || reading) return;
    const last = d.events.at(-1)?.id ?? null;
    reading = true;
    try {
      const r = await itemsApi.one(bot.id, n, last);
      if (!data.itemsEpoch(bot.id, r.epoch)) return;
      const cur = detail ?? d;
      const fresh = last == null ? r.events : r.events.filter(e => e.id > last);
      detail = { item: r.item ?? cur.item, events: [...(last == null ? [] : cur.events), ...fresh].slice(-EVENTS_KEPT), early: last == null ? r.more : cur.early, later: last == null ? false : r.more };
      readErr = '';
    } catch (e) { readErr = msg(e); }
    finally { reading = false; }
  }
  /** The events before the first the card has: the owner asks for them — "Show earlier". A service that does not know
   *  `before` answers the last ones again: nothing earlier comes, and the card says earlier events are not shown here, as
   *  it did before (`noBefore`) */
  let noBefore = $state(false);
  let evsEl = $state<HTMLElement | null>(null);
  async function readBefore() {
    const d = detail; const first = d?.events[0]?.id; if (!d || first == null || reading) return;
    reading = true;
    try {
      const r = await itemsApi.one(bot.id, n, null, first);
      if (!data.itemsEpoch(bot.id, r.epoch)) return;
      const cur = detail ?? d; const older = r.events.filter(e => e.id < first);
      if (!older.length) { if (r.more) noBefore = true; else detail = { ...cur, early: false }; return; }
      detail = { ...cur, events: [...older, ...cur.events], early: r.more };
      readErr = '';
    } catch (e) { readErr = msg(e); }
    finally { reading = false; }
    // the button went with the earliest events: the owner is at the list of them
    await tick(); if (lost()) evsEl?.focus();
  }
  // read when the card opens on a running workspace and when the workspace starts; the events after the last when the
  // copy brings a newer version of the item (a write of the bot, of the owner elsewhere) — once for each version the copy
  // brings, after a read already on its way. Everything is read before the conditions: an effect, like a derived value
  // (Svelte 5.57), follows only what its last run read
  let sawRunning: boolean | null = null;
  let askedFor = -1;
  $effect(() => {
    const r = running; const v = fromCopy?.version ?? -1; const busy = reading; const have = detail?.item.version ?? null; const failed = !!readErr;
    untrack(() => {
      const started = r && sawRunning === false; sawRunning = r;
      if (!r || busy) return;
      if (have == null || started) { if (!failed || started) void read(); return; }
      if (v > have && v !== askedFor) { askedFor = v; void readAfter(); }
    });
  });

  // ---- what the card names: the conversation, a worker
  const common = $derived(bot.chat_session);
  const live = $derived(liveIds(bot)); const opened = $derived(openIds(bot));
  const sessionOf = (id: string) => (data.infoOf({ project: bot.workspace, kind: 'session', id }) as SessionInfo | null);
  /** the conversation of an item: the common chat, one open next to it (both open in the section), or one closed since — then
   *  only named (the platform moves its items to the common chat at its next look). The name is the tree's; when the tree does
   *  not have the conversation (a stopped workspace has no tree), the one the workspace gave the item. A task the bot has set in
   *  a room of the bots: the room, `room` — its id */
  function conv(it: Item): { sub: string | null; name: string; room?: string } {
    const chat = it.chat;
    if (chat === common) return { sub: 'chat', name: t('bots.chat') };
    const s = sessionOf(chat);
    if (inRoom) return { sub: null, name: roomCalled(inRoom, s), room: inRoom };
    if (opened.has(chat)) { const th = threadsOf(bot).find(x => x.session === chat); return { sub: chat, name: threadTitle(s) || it.chat_title || t('bots.th.untitled', { when: when(th?.created_at) }) }; }
    return { sub: null, name: t('item.convClosed', { title: threadTitle(s) || it.chat_title || chat.slice(0, 8) }) };
  }
  const inRoom = $derived(item && item.chat !== common ? data.roomOf(bot.workspace, item.chat) : null);
  /** a worker of the bot the tree has: its conversation opens in the section */
  const workerHere = (id: string) => data.botWorkers(bot).some(w => w.id === id);
  const workerName = (l: ItemLink) => { const s = sessionOf(l.ref); return (s ? s.label || s.title : '') || l.title || l.ref.slice(0, 8); };
  const stateWord = (s: unknown) => (STATUSES.includes(s as ItemStatus) ? t(statusKey(s as ItemStatus)) : '—');
  const whoOf = (e: ItemEvent) => (e.by === 'owner' ? t('item.who.owner') : e.by === 'system' ? t('item.who.system') : bot.name);
  /** the fields an edit names: an object of changes (the events) or a list (a line of the feed) */
  function fields(v: unknown): string {
    const keys = Array.isArray(v) ? v.filter((x): x is string => typeof x === 'string') : v && typeof v === 'object' ? Object.keys(v) : [];
    return keys.map(k => fieldKey(k)).filter((k): k is string => !!k).map(k => t(k)).join(', ') || '—';
  }
  /** what an event of "Progress" says, in the app's words; null — a kind this part does not tell (the question and the
   *  answer, the wait come with their parts) */
  function words(e: ItemEvent): string | null {
    const d = e.data as Record<string, any>;
    switch (e.kind) {
      case 'made': return `${t('item.h.made')} · ${stateWord(d.status)}`;
      case 'edited': return t('item.h.edited', { fields: fields(d.fields) });
      case 'status': return `${stateWord(d.from)} → ${stateWord(d.to)}`;
      case 'commented': return t('item.h.commented');
      case 'linked': { const l = d.link as ItemLink | undefined; return !l ? null : t(l.kind === 'worker' ? 'item.h.linkedWorker' : l.kind === 'url' ? 'item.h.linkedUrl' : 'item.h.linkedFile'); }
      case 'closed': return `${t('item.h.closed', { state: stateWord(d.to) })}${d.forced ? ` — ${t('item.h.forced')}` : ''}`;
      case 'reopened': return t('item.h.reopened');
      // the conversations named in the data are the workspace's words, unchecked: compared, never used as an address
      case 'rehomed': return d.to === common ? t('item.h.rehomedChat') : t('item.h.rehomed');
      // a question: asked — or asked anew in the place of one not answered; answered by an option or in words
      case 'asked': return d.replaced ? t('item.h.askedAgain') : t('item.h.asked');
      case 'answered': return typeof d.option === 'number' && Number.isInteger(d.option) && d.option >= 0 ? t('item.h.answeredOption', { k: d.option + 1 }) : t('item.h.answeredWords');
      // the answer did not reach the bot, the question waits for the owner again
      case 'answer_lost': { const k = lostWhyKey(d.why); return t('item.h.answerLost', { why: k ? `: ${t(k)}` : '' }); }
      // a wait: what it waits for and until when; why it ended — impersonally, the reason's words
      case 'wait_set': { const [k, p] = setWords('wait.h.set', d, workerNameOf, convNameOf); return t(k, p); }
      // (the owner ended it — "The owner has ended the wait")
      case 'wait_over': return d.reason === 'owner' ? t('pz.x.overOwner') : whyWords(d.reason, d.worker, workerNameOf, { id: d.conversation, ended: d.ended, name: convNameOf }) ?? t('wait.why.other');
      default: return null;
    }
  }
  const told = $derived((detail?.events ?? []).map(e => ({ e, w: words(e) })).filter(x => x.w !== null));
  const linkOf = (e: ItemEvent) => (e.kind === 'linked' ? (e.data.link as ItemLink | undefined) ?? null : null);
  /** what an event carries in words: a comment, a note of a close, a question, an answer — the workspace's texts, without
   *  what no view shows */
  const textOf = (e: ItemEvent) => {
    const d = e.data as Record<string, unknown>;
    const v = e.kind === 'commented' ? d.text : e.kind === 'closed' ? d.note : e.kind === 'asked' ? lineText(d.question, 300) : e.kind === 'answered' ? (typeof d.label === 'string' ? lineText(d.label, 80) : d.text) : e.kind === 'wait_set' ? lineText(d.note, 200) : null;
    return noteText(v, 2000);
  };

  // ---- what the task waits for
  /** a worker by the name the tree has, else the first eight characters of its id */
  function workerNameOf(id: string): string { const s = sessionOf(id); return (s ? s.label || s.title : '') || id.slice(0, 8); }
  /** a conversation of the workspace by the app's name of it; null — the tree does not have it */
  function convNameOf(id: string): string | null { const s = sessionOf(id); return s ? s.label || s.title || null : null; }
  /** its time is up: the wake waits in a queue — or, the workspace stopped, for the workspace */
  const overdue = $derived(!!item?.wait?.until && item.wait.until <= nowSec());
  /** the wait moved with the task from a conversation before: "Progress" has the task moved after the wait was set (the
   *  wait's number is the id of its event `wait_set`) */
  const moved = $derived.by(() => { const w = item?.wait; const evs = detail?.events ?? []; return !!w && evs.some(e => e.kind === 'rehomed' && e.id > w.id); });
  /** When a wake the day budget holds goes: the wait's own `retry_at` while it is ahead — soon, the time alone (it is the next
   *  midnight) —; never the list's `next_wake_at`, the nearest wake of all the bot's waits. Null — not known: the copy does
   *  not say, or the time is past */
  const heldAt = $derived.by(() => {
    // (everything is read before the conditions: Svelte 5.57 keeps what a derived value's last run read)
    const at = item?.wait?.retry_at ?? null; const s = nowSec();
    if (!at || at <= s) return null;
    return at - s < 86400 ? new Date(at * 1000).toLocaleTimeString(locale(), { hour: '2-digit', minute: '2-digit' }) : when(at);
  });
  /** the words of a held wake while the workspace takes it: its time when it is known; after midnight by the workspace's clock
   *  when not */
  // (the wake waits in a queue the usage limit holds, the owner's pause — or the core's spending stop)
  const heldWords = (held: string) => (held === 'limit' ? t('pz.w.limit') : held === 'pause' ? t('pz.w.pause') : held === 'host_limit' ? t('hl.w.wake') : held !== 'day_budget' ? t('wait.heldOther') : heldAt ? t('wait.heldDay', { at: heldAt }) : t('wait.heldDayLater'));
  // ---- "×" of the wait: the owner ends it — the bot no longer wakes for it, its wake goes from the queue; only with the service's
  // `bot_pause`. What came of it is said under the card's wait — which goes with it —, and the keyboard's focus goes there
  const canEnd = $derived(data.knows('bot_pause') === true);
  let ending = $state(false);
  let endSaid = $state<{ text: string; bad: boolean } | null>(null);
  let endEl = $state<HTMLElement | null>(null);
  async function endWait(w: ItemWait) {
    if (ending) return; ending = true; endSaid = null;
    try { const r = await agents.botWaitEnd(bot.id, w.id, epoch ?? copy?.epoch ?? null); endSaid = { text: endedWords(r), bad: false }; data.botItemsChanged(bot.id); void readAfter(); }
    catch (e) { endSaid = { text: refusalWords(e, 'pz.x.adapter'), bad: true }; }
    finally { ending = false; }
    // (the press goes with the wait: the focus is at what came of it)
    await tick(); endEl?.focus();
  }
  /** Where the workspace is, as the question says it (BotAsk): a wake whose time is up, or one the day budget holds, waits
   *  for a workspace that is not up — stopped, starting, stopping, failed to start, running with its agentd not answering —:
   *  nothing wakes the bot until it is, and no time is promised. One block of the workspace's start on the card: the
   *  question's when the task asks too — the wait then only says what it waits for */
  const phase = $derived<WsPhase>(wsPhase(bot.workspace, data.project(bot.workspace)?.status ?? (running ? 'running' : null), data.project(bot.workspace)?.reachable ?? null));
  const startOff = $derived(phase === 'starting' || phase === 'stopping');
  const waitsWs = $derived(!!item?.wait && (overdue || !!item.wait.held) && phase !== 'up');
  /** what the wait's block says: why the wake waits — its time up, the day budget —, and where the workspace is (the question
   *  says that, when the task asks) */
  function wsWords(w: ItemWait, asks: boolean): string {
    const lead = w.held ? t(w.held === 'day_budget' ? 'wait.ws.held' : 'wait.ws.heldOther') : t('wait.ws.time', { at: when(w.until) });
    if (asks) return t(phase === 'unreachable' ? 'wait.ws.askUnreachable' : 'wait.ws.ask', { lead });
    return t(`wait.ws.${phase}`, { lead, ws: bot.workspace });
  }

  // ---- where the keyboard's focus goes: the task's state after an answer or a close (what the owner did is said there), the
  // choice of a close when its form opens, the button that opens it when it is put away — when the focus would be nowhere
  let stateEl = $state<HTMLElement | null>(null); let closeOpenEl = $state<HTMLElement | null>(null); let doneEl = $state<HTMLElement | null>(null);
  const lost = () => !document.activeElement || document.activeElement === document.body;
  const focusState = () => void tick().then(() => { if (lost()) stateEl?.focus(); });
  /** "Start the workspace" pressed on this card — the wait's or the question's: once the workspace takes a wake and an answer,
   *  the block with the button is gone, and the owner is at the task's state, not nowhere */
  let started = false;
  function start() { if (startOff) return; started = true; void actions.startWorkspace(bot.workspace); }
  $effect(() => { const p = phase; untrack(() => { if (p === 'up' && started) { started = false; focusState(); } }); });
  async function openClose() { closing = true; closeErr = ''; await tick(); doneEl?.focus(); }
  async function cancelClose() { closing = false; closeErr = ''; await tick(); closeOpenEl?.focus(); }

  // ---- the owner closes it
  let closing = $state(false); let how = $state<'done' | 'canceled'>('done'); let note = $state('');
  let busy = $state(false); let closeErr = $state(''); let closeStatus = $state<number | null>(null);
  const NOTE_MAX = 2000;
  /** characters, as the service counts them (`chars()`) and as an answer is counted */
  const noteChars = $derived([...note].length);
  const over = $derived(noteChars > NOTE_MAX);
  async function close() {
    if (busy || over) return;
    busy = true; closeErr = '';
    try {
      const r = await itemsApi.close(bot.id, n, how, note, epoch);
      // the store was born anew under the card (an adapter that does not check the epoch of the body): the close reached the
      // item of this number in the new list — the card goes, and the panel says which item that was
      if (!data.itemsEpoch(bot.id, r.epoch, { what: 'closed', item: r.item })) { void data.loadBotItems(bot.id); return; }
      if (r.item) detail = { item: r.item, events: detail?.events ?? [], early: detail?.early ?? false, later: detail?.later ?? false };
      closing = false; note = '';
      toast(r.changed ? t('item.closedToast') : t('item.closedSame'));
      focusState();
      void data.loadBotItems(bot.id);
      if (detail) void readAfter();
    } catch (e) {
      closeErr = msg(e); closeStatus = (e as { status?: number }).status ?? null;
      // a conflict: closed otherwise meanwhile, or the store is not the one the card was opened under — the copy is read
      // again, and a store of another epoch closes the card with these words
      if ((e as { status?: number }).status === 409) { data.itemsRefused(bot.id, n, t('item.closeRefused', { why: closeErr })); void data.loadBotItems(bot.id); }
    }
    finally { busy = false; }
  }

  // ---- the owner answers the bot's question (BotAsk.svelte sends it)
  /** The words of a refusal that said the question shown is not the workspace's any more, and the question the card read
   *  after it (null — none; undefined — not read yet): they stand while that is what the card shows — the new question,
   *  or no question at all (answered elsewhere, the task closed) —, not under a question asked later */
  let askWords = $state<{ words: string; ask: number | null | undefined } | null>(null);
  /** the number of the last refusal: the read it asked for names its question only if no other came since */
  let refusals = 0;
  function answered(r: Closed) {
    askWords = null; refusals++;
    // an answer that reached another store (an adapter that does not check the epoch of the body): the card goes, and the panel
    // says which task of the new list it answered
    if (!data.itemsEpoch(bot.id, r.epoch, { what: 'answered', item: r.item })) { void data.loadBotItems(bot.id); return; }
    if (r.item && (!detail || r.item.version >= detail.item.version)) detail = { item: r.item, events: detail?.events ?? [], early: detail?.early ?? false, later: detail?.later ?? false };
    // an answer recorded that waits for a conversation of the bot is not "sent": the card says so in its place; one recorded in the
    // host's inbox and not with the bot yet — its record says where it goes
    const rec = recordedWords(r);
    if (rec) toast(rec, 'info'); else if (r.waitsFor !== 'chat') toast(r.changed ? t('ask.sentToast') : t('ask.sentSame'));
    // the question went with the buttons the owner was at: he is at the task's state now
    focusState();
    void data.loadBotItems(bot.id);
    if (detail) void readAfter();
  }
  /** The last answer was recorded and waits for a conversation of the bot (the task has no living one — its engine was
   *  changed, its conversations closed): said at the task until its conversation is a living one of the bot by the tree —
   *  the platform moves the task to a new common chat once there is one, and the bot gets the answer there */
  const pend = $derived(pendingOf(bot.id, n));
  const living = (chat: string) => live.has(chat) && !!sessionOf(chat);
  const waitsChat = $derived(pend.waits && !!item && !living(item.chat));
  /** the owner's answers of this task in the host's inbox that the question shown does not speak for (botAsk.svelte.ts `strayAnswers`) */
  const stray = $derived.by(() => { const it = item; const all = data.botInbox; void all; return it ? strayAnswers(bot.id, n, it.ask?.id ?? null) : []; });
  $effect(() => { const w = pend.waits; const it = item; if (w && it && living(it.chat)) untrack(() => setPending(bot.id, n, { waits: false })); });
  /** the question shown may not be the workspace's now (another one, none, the task closed, another store, no such task — or
   *  the refusal was about the workspace or the versions, which the words alone tell, and the app does not read them): the
   *  card is read again — a new question comes with its own buttons — and so is the copy. The words stand over what the
   *  card read only when that is another question or none: the same question read again has them at its options, once */
  function refused(status: number | null, words: string) {
    if (!staleRefusal(status)) return;
    const was = item?.ask?.id ?? null;
    const mine = ++refusals; askWords = null;
    data.itemsRefused(bot.id, n, t('ask.refused', { why: words }));
    void data.loadBotItems(bot.id);
    if (running) void read(words).then(() => { if (mine !== refusals) return; const now = detail?.item.ask?.id ?? null; askWords = now !== was ? { words, ask: now } : null; });
  }
</script>

{#snippet linkView(l: ItemLink)}
  {#if l.kind === 'worker'}
    {#if workerHere(l.ref)}<button type="button" class="lnk mono" data-link-worker={l.ref} title={t('bots.ev.open')} onclick={() => onworker(l.ref)}>{workerName(l)}</button>
    {:else}<span class="mono" data-link-worker={l.ref}>{workerName(l)}</span>{/if}
  {:else if l.kind === 'url' && httpUrl(l.ref)}
    <!-- an address the app checked itself: a new tab, without the opener and the referrer; the address stands next to the
         title the bot gave it -->
    <a class="ext" href={l.ref} target="_blank" rel="noopener noreferrer" data-link-url>{l.title ?? l.ref}</a>{#if l.title}{' '}<span class="addr mono" data-link-addr>{l.ref}</span>{/if}
  {:else}
    <span class="mono path" data-link-file>{#if l.title}{l.title}{' · '}{/if}{l.ref}</span>
  {/if}
{/snippet}

<div class="icard" data-item-card={n} data-status={item?.status ?? ''}>
  <div class="ch">
    <button type="button" class="xs ghost back" data-item-back onclick={onback}><Icon name="chevronLeft" size="s" /> {t('bots.side.work')}</button>
    <span class="sp"></span><span class="no num">{t('item.card', { no: t('item.no', { n }) })}</span>
  </div>
  {#if !item}
    {#if readErr}<p class="ferr" role="alert" data-item-error>{readErr}</p>{:else if reading}<p class="muted sm" role="status">{t('common.loading')}</p>{:else}<p class="muted sm">{t('item.notFound')}</p>{/if}
  {:else}
    {@const c = conv(item)}
    <h3 class="title" data-item-title>{item.title}</h3>
    <div class="state">
      <span class="pill {item.status}" tabindex="-1" data-item-state bind:this={stateEl}>{t(statusKey(item.status))}</span>
      {#if !isOpen(item.status)}<span class="muted closed-by" data-item-closed>{#if item.closed_by}{t(`item.closedBy.${item.closed_by}`)}{/if}{#if item.closed_at}{item.closed_by ? ' · ' : ''}{when(item.closed_at)}{/if}</span>{/if}
    </div>
    {#if item.close_note}<p class="cnote pre" data-item-close-note>{item.close_note}</p>{/if}
    <div class="ikv">
      <span class="k">{t('item.conv')}</span>
      <span class="v">{#if c.room}{@const r = c.room}<button type="button" class="lnk" data-item-room={r} title={t('rm.open')} onclick={() => ui.openRoom(r)}>{c.name}</button>{:else if c.sub}<button type="button" class="lnk" data-item-conv={c.sub} title={t('item.openConv')} onclick={() => onconv(c.sub!)}>{c.name}</button>{:else}<span data-item-conv="">{c.name}</span>{/if}</span>
    </div>
    <!-- what the service said when the question shown was not the workspace's any more: at what the card read after it -->
    <p class="ferr said" role="status" data-ask-said>{#if askWords && askWords.ask !== undefined && (item.ask?.id ?? null) === askWords.ask}<span data-ask-refused>{t('ask.refused', { why: askWords.words })}</span>{/if}</p>
    <!-- the bot's question: what the owner is asked for stands right under the task's state -->
    {#if item.ask}
      <div class="sec" data-item-ask={item.ask.id}>
        <h4>{t('ask.title')}</h4>
        <BotAsk bot={{ id: bot.id, name: bot.name, avatar: bot.avatar }} {n} ask={item.ask} {epoch} status={data.project(bot.workspace)?.status ?? (running ? 'running' : null)} reachable={data.project(bot.workspace)?.reachable ?? null} workspace={bot.workspace} onanswered={answered} onrefused={refused} onstart={() => (started = true)} oninbox={() => (ui.section = 'inbox')} />
      </div>
    {:else}
      <!-- the task waits for the owner, and there is no question here to answer (a newer agent under an older service, a
           question the copy left out): said so, with the way to the task's conversation -->
      {#if item.status === 'needs_owner'}<div class="waits" role="status" data-ask-unseen><span>{t(c.room ? 'rm.unseen' : 'ask.unseen')}</span><button type="button" class="sm" data-ask-unseen-open onclick={() => (c.room ? ui.openRoom(c.room) : onconv(c.sub ?? 'chat'))}>{t(c.room ? 'rm.open' : 'item.openConv')}</button></div>{/if}
      <!-- the answer is recorded and waits for a conversation of the bot: not "sent" — the bot gets it once it has one -->
      {#if waitsChat}<div class="waits" role="status" data-ask-waits><span>{t('ask.waitsChat')}</span><button type="button" class="sm" data-ask-waits-open onclick={() => onconv('chat')}>{t('ask.openBot')}</button></div>{/if}
      <!-- the question went while the owner typed his answer: his words, not sent -->
      <BotAskLeft bot={bot.id} {n} />
    {/if}
    <!-- the owner's answer in the host's inbox that the question above does not speak for — the question went (answered elsewhere,
         asked anew, the task closed), and the answer still waits or was not delivered: where it is, and the way to its card in
         "Inbox" for one not delivered. A live region that is always there -->
    <div class="strays" role="status" data-item-answers>{#each stray as e (e.n)}<div class="waits" data-item-answer={e.n} data-item-answer-state={e.state}><span>{itemAnswerWords(e, data.wakeOf(bot.workspace), data.wakes())}</span>{#if e.state === 'failed'}<button type="button" class="sm" data-item-answer-inbox onclick={() => (ui.section = 'inbox')}>{t('ib.item.toInbox')}</button>{/if}</div>{/each}</div>
    <!-- what the task waits for: under its question, when it has one -->
    {#if item.wait}
      {@const w = item.wait}
      <div class="sec wait" data-item-wait={w.id}>
        <div class="wh"><h4>{t('wait.title')}</h4>{#if canEnd}<button type="button" class="icon xs ghost wait-end" data-wait-end={w.id} aria-disabled={ending ? 'true' : undefined} aria-label={t('pz.x.endOf', { no: t('item.no', { n }) })} title={t('pz.x.hint')} onclick={() => endWait(w)}><Icon name="x" size="s" /></button>{/if}</div>
        {#if w.note}<div class="ikv"><span class="k">{t('wait.k.what')}</span><span class="v" data-wait-note>{w.note}</span></div>{/if}
        <!-- the end of a turn of other conversations it waits for — by the app's names of them -->
        {#if w.conversations.length}<div class="ikv"><span class="k">{t('rq.wait.k')}</span><span class="v" data-wait-convs>{w.conversations.map(c => { const n = convNameOf(c); return n ? `«${n}»` : t('rq.wait.unknown'); }).join(', ')}</span></div>{/if}
        {#if w.workers.length}<div class="ikv"><span class="k">{t('wait.k.who')}</span><span class="v" data-wait-workers>{#each w.workers as id, i (id)}{#if i}{', '}{/if}{#if workerHere(id)}<button type="button" class="lnk mono" data-wait-worker={id} title={t('bots.ev.open')} onclick={() => onworker(id)}>{workerNameOf(id)}</button>{:else}<span class="mono" data-wait-worker={id}>{workerNameOf(id)}</span>{/if}{/each}</span></div>{/if}
        <!-- its time up, and why the bot is not awake yet when its wake stands in the conversation's queue (a slot, a turn, the
             owner's word); a wake queued before its time (its workers silent) says only that -->
        {#if w.until}<div class="ikv"><span class="k">{t('wait.k.until')}</span><span class="v" data-wait-until>{when(w.until)}{#if overdue || w.queued}{' · '}<span class="muted" data-wait-passed={w.queued ? 'queued' : ''}>{t(w.queued ? (overdue ? 'wait.passedQueued' : 'wait.queued') : 'wait.passed')}</span>{/if}</span></div>{/if}
        {#if w.held && !waitsWs}<p class="wline" data-wait-held={w.held}>{heldWords(w.held)}</p>{/if}
        {#if moved}<p class="muted xs" data-wait-moved>{t('wait.moved')}</p>{/if}
        <!-- its time is up, or the day budget holds it, and the workspace does not take a wake now: nothing wakes the bot until it
             does. The start is the question's when the task asks: one block of it on the card -->
        <!-- (a live region that is always there while the task waits: its words come and go, so that a screen reader says them) -->
        <div class="live-slot" role="status" data-wait-live>{#if waitsWs}
          {#if item.ask}<p class="wline" data-wait-stopped={phase}>{wsWords(w, true)}</p>
          {:else}
            <div class="waits" data-wait-stopped={phase}>
              <span>{wsWords(w, false)}</span>
              {#if phase !== 'unreachable'}<button type="button" class="sm" data-wait-start aria-disabled={startOff || undefined} onclick={start}><Icon name="play" size="s" /> {phase === 'starting' ? t('ask.starting') : t('ask.start')}</button>{/if}
            </div>
          {/if}
        {/if}</div>
      </div>
    {/if}
    <!-- what came of the owner's end of the wait: the wait goes with it, the words stay -->
    {#if endSaid}<p class="wline ended" class:bad={endSaid.bad} role={endSaid.bad ? 'alert' : 'status'} tabindex="-1" bind:this={endEl} data-wait-ended={endSaid.bad ? 'refused' : 'ended'}>{endSaid.text}</p>{/if}
    {#if item.about}<div class="sec"><h4>{t('item.about')}</h4><p class="pre" data-item-about>{item.about}</p></div>{/if}
    {#if item.links.length}
      <div class="sec"><h4>{t('item.links')}</h4>
        <ul class="links">{#each item.links as l, i (i)}<li data-link-kind={l.kind}><Icon name={l.kind === 'worker' ? 'bot' : l.kind === 'url' ? 'ext' : 'file'} size="s" /><span class="lt">{@render linkView(l)}</span></li>{/each}</ul>
      </div>
    {/if}
    {#if item.done_means}<div class="sec"><h4>{t('item.doneMeans')}</h4><p class="pre" data-item-done>{item.done_means}</p></div>{/if}
    <div class="sec hod" data-item-history aria-busy={reading}>
      <h4>{t('item.history')}</h4>
      {#if !running}<p class="muted sm" data-item-history-stopped>{t('item.historyStopped')}</p>
      {:else}
        {#if readErr}<p class="ferr" role="alert" data-item-error>{readErr}</p>{#if !detail}<button type="button" class="xs" disabled={reading} onclick={() => read()}>{t('common.retry')}</button>{/if}{/if}
        {#if detail}
          {#if detail.early}
            {#if noBefore}<p class="muted xs" data-item-early>{t('item.historyEarly')}</p>
            {:else}<button type="button" class="xs ghost earlier" data-item-earlier aria-disabled={reading || undefined} onclick={readBefore}>{t('item.historyEarlier')}</button>{/if}
          {/if}
          {#if !told.length}<p class="muted sm">{t('item.historyNone')}</p>{/if}
          <ol class="evs" tabindex="-1" bind:this={evsEl}>
            {#each told as x (x.e.id)}
              {@const l = linkOf(x.e)}
              {@const tx = textOf(x.e)}
              <li class="ev" data-event={x.e.kind} data-by={x.e.by}>
                <span class="et num">{x.e.ts ? when(x.e.ts) : ''}</span>
                <span class="ew"><b class="who">{whoOf(x.e)}</b>{' · '}{x.w}{#if l}{' '}{@render linkView(l)}{/if}{#if tx}<span class="pre q">{tx}</span>{/if}</span>
              </li>
            {/each}
          </ol>
          {#if detail.later}<button type="button" class="xs ghost" data-item-more disabled={reading} onclick={readAfter}>{t('item.historyMore')}</button>{/if}
        {:else if reading}<p class="muted sm" role="status">{t('common.loading')}</p>{/if}
      {/if}
    </div>
    {#if isOpen(item.status)}
      <div class="sec close" data-item-close>
        {#if !closing}
          <button type="button" class="sm" data-item-close-open disabled={!running} bind:this={closeOpenEl} onclick={openClose}>{t('item.closeOpen')}</button>
          {#if !running}<p class="muted xs">{t('item.closeStopped')}</p>{/if}
        {:else}
          <!-- done or canceled: two buttons that stay pressed, each in the order of Tab (a radiogroup promised arrows it did not
               have) -->
          <div class="seg how" role="group" aria-label={t('item.closeOpen')}>
            <button type="button" data-close-how="done" class:active={how === 'done'} aria-pressed={how === 'done'} disabled={busy} bind:this={doneEl} onclick={() => (how = 'done')}>{t('item.closeDone')}</button>
            <button type="button" data-close-how="canceled" class:active={how === 'canceled'} aria-pressed={how === 'canceled'} disabled={busy} onclick={() => (how = 'canceled')}>{t('item.closeCancel')}</button>
          </div>
          <label class="nl" for="{uid}-note">{t('item.closeNote')}</label>
          <textarea id="{uid}-note" rows="3" bind:value={note} disabled={busy} aria-describedby="{uid}-note-h"></textarea>
          <p class="muted xs" id="{uid}-note-h">{t('item.closeNoteHint')}</p>
          {#if over}{@const by = noteChars - NOTE_MAX}<p class="ferr" role="status" data-close-over>{tn('item.noteOver', by, { n: by.toLocaleString(locale()) })}</p>{/if}
          <div class="acts"><button type="button" class="sm ghost" data-item-close-cancel disabled={busy} onclick={cancelClose}>{t('rt.cancel')}</button><button type="button" class="sm primary" data-item-close-go aria-disabled={busy || over || undefined} onclick={close}>{busy ? t('item.closing') : t('item.closeGo')}</button></div>
        {/if}
        {#if closeErr}<p class="ferr" role="alert" data-item-close-error>{t(closeStatus != null && closeStatus < 500 ? 'item.closeRefused' : 'item.closeMayBeLost', { why: closeErr })}</p>{/if}
      </div>
    {:else if closeErr}
      <!-- a close refused because the task was closed otherwise meanwhile — the copy brings it closed at once: the words and
           the reason the owner typed stay, not gone with the form -->
      <div class="sec close" data-item-close>
        <p class="ferr" role="alert" data-item-close-error>{t(closeStatus != null && closeStatus < 500 ? 'item.closeRefused' : 'item.closeMayBeLost', { why: closeErr })}</p>
        {#if note.trim()}<p class="muted xs" data-item-close-note-left>{t('item.closeNoteLeft')}</p><p class="pre cnote" data-item-close-note-text>{note.trim()}</p>{/if}
      </div>
    {/if}
  {/if}
</div>

<style>
  .icard { display: flex; flex-direction: column; gap: 10px; min-width: 0; }
  .ch { display: flex; align-items: center; gap: 8px; min-width: 0; }
  .back { display: inline-flex; align-items: center; gap: 4px; color: var(--fg-2); }
  .no { flex: none; font-size: 12px; color: var(--fg-3); }
  /* what the bot wrote: one long word does not widen the panel */
  .title { margin: 0; font-size: 15px; font-weight: 650; line-height: 1.35; overflow-wrap: anywhere; min-width: 0; }
  .state { display: flex; align-items: center; gap: 8px; flex-wrap: wrap; min-width: 0; font-size: 12px; }
  .pill { flex: none; display: inline-flex; align-items: center; height: 22px; padding: 0 9px; border-radius: 999px; border: 1px solid var(--line-2); background: var(--bg-2); color: var(--fg-2); white-space: nowrap; }
  .pill.needs_owner { border-color: var(--warn); color: var(--warn-text, var(--warn)); }
  .pill:focus { outline: none; } .pill:focus-visible { outline: 2px solid rgb(var(--accent-rgb) / .6); outline-offset: 2px; }
  /* the service's words over the question: a live region that is always there — with nothing to say, no line and no gap */
  .said:empty { margin-top: -10px; }
  .pill.working { color: var(--fg-1); }
  .pill.done { border-color: var(--ok); color: var(--ok); }
  /* what waits for an event: the colour it has in the list and on "Work" */
  .pill.waiting { border-color: var(--info); color: var(--info-text, var(--info)); }
  /* a wake the day budget holds: said as a line of its own */
  .wline { margin: 0; padding: 6px 9px; border-radius: var(--r-1); background: var(--warn-soft); color: var(--fg-1); font-size: 12px; line-height: 1.45; overflow-wrap: anywhere; }
  .wait .ikv .v { overflow-wrap: anywhere; }
  .waits > button[aria-disabled="true"] { opacity: .45; cursor: not-allowed; }
  .closed-by { min-width: 0; overflow-wrap: anywhere; }
  .ikv { display: flex; align-items: baseline; gap: 10px; min-width: 0; font-size: 12.5px; }
  .ikv .k { flex: none; min-width: 72px; color: var(--fg-3); }
  .ikv .v { flex: 1 1 auto; min-width: 0; overflow-wrap: anywhere; }
  .sec { display: flex; flex-direction: column; gap: 5px; min-width: 0; }
  .sec h4 { margin: 0; font-size: 11px; font-weight: 600; letter-spacing: .05em; text-transform: uppercase; color: var(--fg-3); }
  /* the head of the wait with its "×" */
  .wh { display: flex; align-items: center; gap: 6px; min-width: 0; } .wh h4 { flex: 1 1 auto; min-width: 0; }
  .wh .wait-end { flex: none; color: var(--fg-3); } .wh .wait-end:hover { color: var(--bad); }
  .wline.ended { background: var(--bg-3); } .wline.ended.bad { background: var(--bad-soft); color: var(--bad); } .wline.ended:focus { outline: none; }
  :global(:root[data-scheme="classic"][data-theme="light"]) .wline.ended.bad { color: #b22e2e; }
  .pre { margin: 0; white-space: pre-wrap; overflow-wrap: anywhere; font-size: 12.5px; line-height: 1.5; color: var(--fg-1); min-width: 0; }
  .cnote { padding: 6px 9px; border-left: 2px solid var(--line-3); color: var(--fg-2); }
  .links { list-style: none; margin: 0; padding: 0; display: flex; flex-direction: column; gap: 4px; min-width: 0; font-size: 12.5px; }
  .links li { display: flex; align-items: baseline; gap: 6px; min-width: 0; }
  .links li > :global(svg) { flex: none; color: var(--fg-3); align-self: center; }
  .lt { flex: 1 1 auto; min-width: 0; overflow-wrap: anywhere; }
  .lnk { display: inline; height: auto; min-height: 0; padding: 0; border: 0; background: transparent; color: var(--fg-1); font: inherit; text-align: left; white-space: normal; overflow-wrap: anywhere; text-decoration: underline dotted rgb(var(--accent-rgb) / .7); text-underline-offset: 3px; cursor: pointer; }
  .lnk.mono { font-family: var(--mono); font-size: .95em; }
  .lnk:hover { color: var(--accent); }
  .ext { color: var(--accent); overflow-wrap: anywhere; }
  .addr { font-size: 11px; color: var(--fg-3); overflow-wrap: anywhere; }
  .path { font-size: 11.5px; color: var(--fg-2); overflow-wrap: anywhere; }
  .evs { list-style: none; margin: 0; padding: 0; display: flex; flex-direction: column; gap: 5px; min-width: 0; }
  .evs:focus { outline: none; }
  .earlier { align-self: flex-start; color: var(--fg-2); }
  .earlier[aria-disabled="true"] { opacity: .45; cursor: not-allowed; }
  .ev { display: flex; align-items: baseline; gap: 7px; min-width: 0; font-size: 12px; line-height: 1.45; color: var(--fg-2); }
  /* today — the time; an earlier day — the date with it (a task lives for days) */
  .et { flex: none; min-width: 36px; white-space: nowrap; color: var(--fg-3); font-size: 11.5px; }
  .ew { flex: 1 1 auto; min-width: 0; overflow-wrap: anywhere; }
  .who { font-weight: 500; color: var(--fg-1); }
  .q { display: block; margin-top: 2px; padding-left: 8px; border-left: 2px solid var(--line-2); font-size: 12px; color: var(--fg-2); }
  .close { padding-top: 4px; border-top: 1px solid var(--line-1); }
  .close > button { align-self: flex-start; }
  /* off while the close goes, and the focus stays on it */
  .close button[aria-disabled="true"] { opacity: .45; cursor: not-allowed; }
  .how { align-self: flex-start; max-width: 100%; }
  .how button { min-width: 0; height: auto; min-height: 26px; padding: 3px 10px; white-space: normal; }
  .nl { font-size: 12px; color: var(--fg-2); }
  .close textarea { width: 100%; font-size: 12.5px; line-height: 1.5; resize: vertical; }
  .acts { display: flex; justify-content: flex-end; gap: 8px; flex-wrap: wrap; }
  .ferr { margin: 0; font-size: 12px; color: var(--bad); overflow-wrap: anywhere; }
  /* an answer recorded that waits for a conversation of the bot: what will happen, and the way to give it one */
  .waits { display: flex; align-items: center; gap: 6px 10px; flex-wrap: wrap; padding: 7px 10px; border: 1px solid var(--line-2); border-radius: var(--r-2); background: var(--bg-2); font-size: 12px; line-height: 1.45; color: var(--fg-1); }
  .waits > span { flex: 1 1 200px; min-width: 0; overflow-wrap: anywhere; }
  .strays { display: flex; flex-direction: column; gap: 6px; }
  .strays:empty { display: none; }
  .waits > button { flex: none; }
  p.muted { margin: 0; overflow-wrap: anywhere; }
  .sp { flex: 1; }
  /* a finger, or a window as narrow as a phone (the one rule of the presses of the tasks and the questions) */
  @media (any-pointer: coarse), (max-width: 599px) {
    .back, .close > button, .acts button, .waits > button, .earlier { min-height: 44px; }
    .wh .wait-end { min-width: 44px; min-height: 44px; }
    .how button { min-height: 44px; padding: 0 14px; }
    .lnk { padding: 6px 0; }
  }
</style>
