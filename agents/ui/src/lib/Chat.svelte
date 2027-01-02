<script lang="ts">
  // Agent session card, the Chat view: the session journal from cloudos-agentd over WebSocket (first everything after the
  // last known seq, then live), messages, tool calls with results, permission and agent question cards answered from
  // here, a composer with photos. The process lives in the workspace — the window and the tab can be closed.
  import { onMount, onDestroy, tick, untrack, type Snippet } from 'svelte';
  import { codeDraft, draftSig } from './codeDrafts.svelte';
  import { api, agents, OfflineError, TimeoutError, type SessionInfo, type SessionEvent, type Scheduled, type Skill, type QueuedItem, type Bot, type BotBody, type EngineChoice } from './api';
  import { actions, when, whenWords, ui, phone, touch, same, data, money, asleep, cutOff, engineTitle, picturesByWord, shortModel } from './state.svelte';
  import { t, tn, locale, fmt } from './i18n';
  import Icon from './Icon.svelte';
  import { adapterFor, retiredOf, rowModel, type Ctx } from './adapters';
  import { menu } from './menu.svelte';
  import { modePanel, type ModePanelSource } from './modePanel.svelte';
  import { modelPicker, type ModelPickerSource } from './modelPicker.svelte';
  import type { PickChange, PickStart } from './ModelPicker.svelte';
  import { routeKind } from './modelPick';
  import { engineNextOf, engineLeftOf, movedOf, engineAt, recapOf, engineSwitchOf, switchOpen, botEngineWarn, type Moved } from './engineNext';
  import { botEngine } from './botEngine.svelte';
  import { toast } from './toast.svelte';
  import type { Caps } from './api';
  import Md from './Md.svelte';
  import Answer from './Answer.svelte';
  import type { Place } from './answerLook.svelte';
  import { turnAt } from './turnFiles';
  import Mic from './Mic.svelte';
  import { insertAt, applyInterim, voice, sentencesFrom, parseCommand, matchProject, plainText, type VoiceCommand, type Interim } from './voice.svelte';
  import { holdWake, dropWake } from './wakelock';
  import { enqueueOutbox, listOutbox, delOutbox, flushOutbox, type OutboxItem } from './outbox';
  import { getChat, putChat, delChat, PAGE } from './chatCache';
  import { notify, kindName, kindIcon, withoutReportsNote } from './notify.svelte';
  import { botModes, botTool, toolJson, eventSummary, roomRead, dedent, withoutBotHead } from './bots';
  import { maxThreads, liveIds, waitsWake } from './botThreads';
  import { bounded } from './bounds';
  import { FEED_OPS, ITEM_TOOLS, statusKey, fieldKey, isStatus, lineText, noteText, answerMark, lostWhyKey, link as itemLink, requestId, type AnswerMark, type Item } from './botItems';
  import { setWords, whyWords, wakeWords, heldByBudget, unpricedWords, threadWord } from './botWaits';
  import { around } from './botPanel';
  import { refusalOf, resetsOf, engineNamed, oneLine } from './botWorkers';
  import './subagents.css';
  import SpawnGroup from './SpawnGroup.svelte';
  import BgLine from './BgLine.svelte';
  import BgShelf from './BgShelf.svelte';
  import WorkersDock from './WorkersDock.svelte';
  import QueueHead from './QueueHead.svelte';
  import SubagentPane from './SubagentPane.svelte';
  import { readWork, shelfOf, type Bg, type ShelfItem, type Sub } from './subagents';
  import { opened } from './subOpen.svelte';
  import { copiesTold } from './botCopies';
  import { pairRequests, askWords, outcomeSaid, movedWords, kindOf, reqIcon, openedOf, REQ_TOOLS, outcomeEventWords, jobEventWords, type ReqPair } from './botRequests';
  import { heldOf, composerWords, stateWords, offQueueWord, queueKind, goOnWords, noteOf, stopLifts, workerLimitWords, failedWords, FAILED_WHY, workersTold, pauseOf, refusalWords, endedWords, queueUntil, type Held } from './botPause';
  import { entryOf, isOpen, countsOf, countsWords, stateLine, downWords, inboxAct, againWords, shortNo, type InboxEntry } from './botInbox';
  import { spendOf, spendComposerWords, spendQueueWord, continuation, spendRefusal, stopWhy, exhausted, accountNextOf, accountNextWords } from './botLimits';
  import BotAvatar from './BotAvatar.svelte';
  import BotInboxCard from './BotInboxCard.svelte';
  import PlanText from './PlanText.svelte';
  import { changeOf, planOf } from './pending';
  import { unfold } from './unfold';
  import { viewport, fullness } from './viewport.svelte';
  import { fold, foldTop, keepPlace, keepFocus } from './fold.svelte';
  import { talk, type Voice } from './talk.svelte';
  import { talksOf, placed, seen, heldBack, voiceOf, type TalkGroup, type TalkLine } from './talks';
  import { forEyes, inOneRow } from './talkText';
  import TalkStrip from './TalkStrip.svelte';
  import ChatFiles from './ChatFiles.svelte';
  import SentFiles from './SentFiles.svelte';
  import * as files from './chatFiles.svelte';
  import { readFiles, withoutFiles } from './chatFence';
  import { readTalk, withoutTalk, type TalkPart } from './msgFence';
  import { messengersOn, msgMarks } from './messengers.svelte';
  import TalkMark from './TalkMark.svelte';
  import { deviceId } from './device';
  import { chatKey, footOf, looking, marks, numbered, Reading, type Edge, type Fresh } from './readMarks.svelte';
  import { givenBy, type Given } from './uploads';
  import { keepSkills, skillsBlock, skillsOf, withSkills } from './skillsNote';
  // `onfresh` — how many live messages came (those the feed counts as new for its "↓ N"): the pane over it says so on its tab while a view of a bot covers it
  // (SessionPane with `views`) `onside` — told whether the conversation is laid out in width (a low screen, below); `lead` — what its pane draws over the feed the
  // whole width (a worker's strip, the lines of the section of bots: SessionPane.svelte): laid out in width, the pane leaves it to the composer's column, over
  // everything in it, and the feed keeps the whole height (pass B) `room` — the chat is a bot's place in a room of the bots: it is read here and written to in the
  // room; null — of a room that is gone. By this word alone, not by what the core says of the chat: it says nothing of one in a workspace that does not run, and no
  // field may stand here then either `covered` — a view of a bot lies over the chat: nothing is asked for what is not seen
  let { project, id, onchange, onfresh, onside, lead, room, covered = false, looked = true }: { project: string; id: string; onchange?: () => void; onfresh?: (n: number) => void; onside?: (side: boolean) => void; lead?: Snippet; room?: { id: string; name: string } | null; covered?: boolean; /** it is the chat the owner looks at: of the cards of the canvas the one he has picked */ looked?: boolean } = $props();
  const readOnly = $derived(room !== undefined);
  /** the room itself is on the screen, and this chat lies over it ("What the bot read and did"): nothing leads
  there */
  const overRoom = $derived(!!room && ui.section === 'routines' && ui.botsTab === 'bots' && ui.roomSel === room.id);
  let events = $state<SessionEvent[]>([]);
  let info = $state<SessionInfo | null>(null);
  let conn = $state<'connecting' | 'live' | 'lost'>('connecting');
  let connectedOnce = $state(false);
  const DRAFT = untrack(() => `agents.draft.${project}:${id}`);
  const draftState = codeDraft(DRAFT);
  // editing a sent message (the composer in edit mode), the queue and scheduled messages, input history, draft
  const queued = $derived<QueuedItem[]>(info?.queued ?? []);
  // A conversation of a bot whose queued messages wait for more than its own turn: as many of the bot's conversations are
  // in a turn as it may have at once ("at a time"), and what is queued here goes by itself when one of them ends its turn.
  // The session's own info says so (`waits_for`), refreshed at every `queued` / `unqueued` and at the feed's note about the
  // wait; what is queued is shown as waiting, with the reason over it. Only a conversation at rest waits so: one in a turn
  // has its own turn to wait for, one without a process is started by the next message.
  const waitsSlot = $derived(info?.waits_for === 'slot' && info.status === 'idle');
  const slotWhy = $derived.by(() => { const b = data.botOf(info); return b ? t('bots.th.slotWhy', { n: maxThreads(b) }) : t('bots.th.slotWhyPlain'); });
  // A conversation of a bot whose budget is used up (`waits_for: "budget"`): what it spent without the owner's word reached
  // the bot's budget of a conversation, and the bot's events in its queue wait for the owner's message — which goes as
  // always ("Send") and starts the count anew. Over the queue — why, with the sum the feed's note of the hold says
  // (`agent_note {waits_for: "budget", spent_usd, budget_usd, unpriced_turns}`, the last one); the items the budget holds —
  // "waits for your word". The record's own `budget` says the sum first: the note may not be in the feed that is loaded.
  const waitsBudget = $derived(info?.waits_for === 'budget');
  const budgetWhy = $derived.by(() => {
    // (everything is read before the conditions: Svelte 5.57 keeps what a derived value's last run read)
    const held = waitsBudget; const evs = events; const rb = info?.budget;
    if (!held) return '';
    if (rb && typeof rb === 'object') {
      const s = bounded(rb.spent_usd, 'usd'); const b = bounded(rb.budget_usd, 'usd'); const n = bounded(rb.unpriced_turns, 'count');
      if (s != null && b != null && b > 0) return t('wait.budget.over', { spent: money(s), budget: money(b), unpriced: unpricedWords(n ?? 0) });
    }
    for (let i = evs.length - 1; i >= 0; i--) {
      const e = evs[i] as SessionEvent;
      if (e.kind !== 'system' || e.subtype !== 'agent_note' || e.data?.waits_for !== 'budget') continue;
      // (sums and a count that can be true, bounds.ts: else the words without the sum)
      const s = bounded(e.data.spent_usd, 'usd'); const b = bounded(e.data.budget_usd, 'usd'); const n = bounded(e.data.unpriced_turns, 'count');
      if (s == null || b == null || b <= 0) break;
      return t('wait.budget.over', { spent: money(s), budget: money(b), unpriced: unpricedWords(n ?? 0) });
    }
    return t('wait.budget.overBare');
  });
  // What holds a bot's conversation or worker by its record — the usage limit of its account (`waits_for: "limit"`, `limit_until`), the
  // owner's pause of the bot (`pause`; after "Stop everything" by the bot's record), the wait of its settings after the adapter's start
  // (`settings`) — said under the composer (botPause.ts `composerWords`); the limit's time with any word: the owner's message waits for
  // that reset too. Everything is read before the conditions (Svelte 5.57) (a worker whose going on is called off — `continues: false`
  // —, one the day budget puts off — `day_budget`, `wait_until`)
  const hold = $derived.by(() => { const i = info; const w = i?.waits_for; const lu = i?.limit_until; const b = data.botOf(i); const read = [w, lu, i?.continues, i?.wait_until, i?.status]; void read; return i?.bot ? heldOf(i, b) : null; });
  /** what the composer's line of state says of it: "paused until 14:00 (sign-in limit)", "paused", "waits for settings", "the platform’s spending limit" —
  the list's words */
  const heldLabel = $derived(!hold ? '' : stateWords(hold));
  // The core's spending stop (`waits_for: "host_limit"`) is said by the bot's verdict at the service — why and what is left (`host_limit` of its record,
  // the frame `bots`): used up — no message is taken (the core and the service answer 402), the margin of the lifting — the owner's word goes, behind a
  // continuation after a limit that waits in the queue it waits for the stop too (botLimits.ts `spendComposerWords`); "The bot starts no turn by itself"
  // alone would not be true then. (Everything is read before the conditions: Svelte 5.57)
  const holdWords = $derived.by(() => { const h = hold; const s = spendOf(data.botOf(info)); const behind = queued.some(continuation); if (!h) return ''; return composerWords(h, h.kind === 'spend' ? spendComposerWords(s, h.until, behind) : undefined); });
  // …and the bot's new sign-in: a conversation in a turn, in the owner's terminal, or of an engine that cannot bring it back takes it later —
  // 'The sign-in changes after the turn — to "Personal Claude"' (its record's `account_next`; the account's label by `GET /accounts`)
  const accountNext = $derived.by(() => { const n = accountNextOf(info); void data.accounts; return n ? accountNextWords(n) : ''; });
  /** What a queued item waits for while a hold keeps the conversation: the limit with its time — everything, the owner's word too, "goes at
   *  14:00"; the end of the chain — the bot's own waits for the owner's word; the owner's pause — the bot's own (a message the owner scheduled —
   *  "scheduled — waits for the pause to be lifted"), and after "Stop everything" the owner's words queued before it; the wait of the settings —
   *  the bot's own. A message the owner scheduled that the owner's word behind it in the same queue takes along past the pause or the wait of
   *  the settings — "scheduled — goes with your message", not held (`held: false`). Null — it goes as before */
  function heldWord(q: QueuedItem, h: Held | null, list: readonly QueuedItem[]): { text: string; held: boolean } | null {
    if (!h) return null;
    // (a worker whose going on is called off: nothing of its queue goes by itself — "does not go by itself — the worker is stopped", not
    // "waits for the pause to be lifted"; after the word of the core's stop or of the wait of the settings)
    const off = offQueueWord(h); if (off) return { text: off, held: true };
    // (the core's spending stop: the bot's own waits for it, and from the first continuation after a limit on the owner's word too)
    if (h.kind === 'spend') { const w = spendQueueWord(q, list, h.until); return w ? { text: w, held: true } : null; }
    const kind = queueKind(q); const own = !!q.bot_event || !!q.from_bot || !!kind;
    const said = (text: string) => ({ text, held: true });
    if (h.kind === 'limit') return h.until ? said(whenWords('pz.q.limitAt', h.until)) : own ? said(t('pz.q.limitHolds')) : null;
    // (one the day budget puts off — what waits goes at that midnight)
    if (h.kind === 'day') return h.until ? said(whenWords('pz.q.limitAt', h.until)) : null;
    // (the owner's words: queued before "Stop everything" they wait for the lifting — an entry of the inbox by the time it was
    // written)
    const p = pauseOf(data.botOf(info));
    const before = (x: QueuedItem) => { const at = bounded((x.inbox as { at?: unknown } | null | undefined)?.at ?? x.ts, 'time'); return !!(h.stop && p?.at && at && at <= p.at); };
    if (kind === 'scheduled' && !before(q)) {
      const i = list.findIndex(x => x.id === q.id);
      if (i >= 0 && list.slice(i + 1).some(x => !x.bot_event && !x.from_bot && !queueKind(x) && !before(x))) return { text: t('pz.q.along'), held: false };
    }
    if (h.kind === 'settings') return own ? said(t('bots.th.st.waiting_settings')) : h.until ? said(whenWords('pz.q.limitAt', h.until)) : null;
    if (own) return said(kind === 'scheduled' ? t('pz.q.scheduled') : t('pz.q.paused'));
    if (before(q)) return said(t('pz.q.paused'));
    return h.until ? said(whenWords('pz.q.limitAt', h.until)) : null;
  }
  /** the notes of the pause lifted that name no pause (an older adapter) after a note of "Stop everything" in this feed: they say the
   *  workers it stopped stand */
  const stopLifted = $derived(stopLifts(events));
  // ---- the host's inbox: what the owner writes a conversation of a bot — its common chat or one open next to it, by the bot's record,
  // known whether its workspace runs or not — is recorded by the service first and delivered when the workspace takes it (`POST
  // /bots/{id}/inbox`): a stopped workspace, a busy conversation, a broken connection lose nothing, and the same message sent again after a
  // broken connection goes under the same request_id (the same record comes back). Only with a service that has it (`data.hasInbox`); an
  // edit of the history and a command go as before, and so does any other conversation. (Everything a value may need is read before its
  // conditions: Svelte 5.57 keeps what its last run read.)
  const inboxBot = $derived.by((): Bot | null => { const on = data.hasInbox(); const list = data.bots; return on ? list.find(b => b.workspace === project && liveIds(b).has(id)) ?? null : null; });
  // (its records are shown here while this conversation is: read once, then by their signals — and by a snapshot, state.svelte.ts)
  const inboxBotId = $derived(inboxBot?.id ?? null);
  $effect(() => { const b = inboxBotId; if (b) return untrack(() => data.showBotInbox([b])); });
  // which of its messages the owner has sent from a messenger, and whether the answers went back there
  const talkOn = $derived(!!inboxBotId && messengersOn());
  $effect(() => { const on = talkOn, p = project, c = id; if (on) return untrack(() => msgMarks.show(p, c)); });
  const talkMarks = $derived(talkOn ? msgMarks.of(project, id) : []);
  const talkFrom = $derived({ qid: new Map(talkMarks.filter((m) => m.qid).map((m) => [m.qid!, m])), seq: new Map(talkMarks.filter((m) => m.seq).map((m) => [m.seq!, m])) });
  // (one text may be the answer to several of his words: a line for each messenger it went to, and of two words of one the one that did not go)
  const talkEnds = $derived.by(() => { const by = new Map<number, typeof talkMarks>(); for (const m of talkMarks) if (m.end && m.went) { const l = by.get(m.end) ?? []; const i = l.findIndex((x) => x.via === m.via); if (i < 0) l.push(m); else if (l[i].went !== 'failed') l[i] = m; by.set(m.end, l); } return by; });
  /** its records of this conversation, as the bot's records were last read */
  const inboxOwn = $derived.by((): InboxEntry[] => { const b = inboxBot; const all = data.botInbox; const l = b ? all[b.id] : null; return l ? l.entries.filter(e => e.chat === id) : []; });
  /** "queued N · not delivered M" of this conversation */
  const inboxCount = $derived(countsWords(countsOf(inboxOwn)));
  /** the records shown under the composer: those that wait, are under way or were not delivered — and those the adapter has that its
   *  queue here does not show (a stopped workspace has no queue to show); one the queue shows is its card there (`in:<n>`) */
  const inboxShown = $derived.by((): InboxEntry[] => { const own = inboxOwn; const q = queued; const qids = new Set(q.map(x => x.qid).filter((x): x is string => typeof x === 'string')); return own.filter(e => (e.state === 'failed' || isOpen(e)) && !(e.state === 'queued' && qids.has(`in:${e.n}`))); });
  /** the workspace as the tree has it, and whether it takes no message now: stopped, starting, or its agent does not answer */
  const proj = $derived(data.project(project));
  const wsDown = $derived.by(() => { const b = inboxBot; const p = proj; return !!b && !!p && (p.status !== 'running' || p.reachable === false); });
  const wsRunning = $derived(proj?.status === 'running');
  /** what the composer says then: whether the host wakes it — "…I will start it and pass the message on", "…wake on a message is off
   * — it goes once you start it" —, that it starts, what holds the wake */
  /** …the core's spending limit is used up, by the service's verdict on the bot's workspace (the service looks at a workspace that
   *  does not run too — `data.spendSaid`): no new message is recorded while it holds (the inbox answers 402, whatever the wake's
   *  switch) — said as under a running workspace's composer, in the place of the wake's words, which would promise "I will start
   *  it and pass the message on"; a service from before says nothing of a stopped workspace's verdict */
  const downOut = $derived.by(() => { const down = wsDown; const p = proj; const s = spendOf(inboxBot); const said = data.spendSaid(p?.status === 'running'); return down && !!p && said && exhausted(s) ? s : null; });
  const downSaid = $derived.by(() => {
    const p = proj; const down = wsDown; const b = inboxBot; const wake = data.wakeOf(project); const wakes = data.wakes(); const starting = data.startingOf(project); const stopAll = data.knows('bot_pause') === true && pauseOf(b)?.by === 'stop_all'; const out = downOut;
    // (with files in the field nobody is woken by the message: they have to lie there first; once it waits, it says itself what for)
    const withFiles = draftState.files.length > 0; if (down && p && withFiles && !out) return draftState.waits ? '' : t(`cf.w.${files.downOf(project) || 'silent'}`);
    return !down || !p ? '' : out ? spendComposerWords(out, null, false) : downWords({ running: p.status === 'running', reachable: p.reachable, starting, wake, wakes, stopAll });
  });
  /** …the core's spending limit holds the wake, or is used up by the verdict: a new message is not recorded while it does — the warning's
   * tone */
  const downSpent = $derived.by(() => { const down = wsDown; const p = proj; const w = data.wakeOf(project); const on = data.wakes(); const out = downOut; return !!out || (down && on && p?.status !== 'running' && !data.startingOf(project) && w?.state === 'held' && w.held === 'budget'); });
  /** the line of state while the workspace takes no message: starting, its agent silent, stopped */
  const downLabel = $derived(proj?.status === 'running' ? t('ib.agentSilent') : data.startingOf(project) ? t('ask.wsStartingState') : t('bots.st.stopped'));
  /** a press of "Retry" or "Remove" under way, and what the last one or a send came to — in live regions that are always there */
  let inboxBusy = $state<{ n: number; action: 'retry' | 'dismiss' } | null>(null);
  /** `quiet` — the words of a send whose record stands under the composer anyway: for a screen reader only, with nothing to close them
   *  by — they go with what they say: `of` — the record as it was then */
  let inboxSaid = $state<{ text: string; bad: boolean; title?: string; quiet?: boolean; of?: { n: number; state: string; why: string | null } } | null>(null);
  /** the words of the composer's error with a record's number whole — the title of the error that is `of` (the number is short in the words) */
  let errorWhole = $state<{ of: string; title: string } | null>(null);
  /** the draft the composer's words are about: words opened whole (unfold.ts) fold again once it is another */
  const foldKey = $derived(`${draftState.images.length}:${draftState.files.length}:${draftState.text}`);
  $effect(() => { const of = inboxSaid?.quiet ? inboxSaid.of : undefined; const own = inboxOwn; if (!of) return; const e = own.find(x => x.n === of.n); if (!e || e.state !== of.state || e.why !== of.why) untrack(() => { inboxSaid = null; }); });
  async function onInboxAct(e: InboxEntry, action: 'retry' | 'dismiss') {
    if (inboxBusy) return;
    inboxBusy = { n: e.n, action }; inboxSaid = null;
    try { inboxSaid = await inboxAct(e, action); } finally { inboxBusy = null; }
    // (the card goes with its record: the keyboard's focus is at what came of the press, as "×" of a wake has it)
    await tick(); composerEl?.querySelector<HTMLElement>('[data-inbox-said] [tabindex], [data-inbox-refused] [tabindex]')?.focus();
  }
  /** the number of a record of the inbox a queued item or a message of the feed came from (`qid` `in:<n>`); null — none */
  const inboxQid = (qid: unknown): number | null => { const m = typeof qid === 'string' ? /^in:(\d{1,16})$/.exec(qid) : null; const n = m ? Number(m[1]) : 0; return Number.isSafeInteger(n) && n > 0 ? n : null; };
  /** The request_id the draft's message goes under through the host's inbox: the one the draft has (codeDrafts.svelte.ts `resend`) while
   *  it is that same message — a send whose answer did not come, here, after a visit to another conversation, after a reload —, else a
   *  new one; `repeat` — it is the draft's own */
  const ridOf = (sig: string): { rid: string; repeat: boolean } => { const r = draftState.resend; return r && r.sig === sig ? { rid: r.rid, repeat: true } : { rid: requestId(), repeat: false }; };
  /** the answer to the draft's message did not come: said while the draft is that message — the words go with its request_id */
  const unsure = $derived(!!inboxBot && !!draftState.resend?.unsure && !draftState.sending && !draftState.editing);
  /** The owner's message through the host's inbox: `sent` — recorded by this request (its record goes into the bot's records at once);
   *  `repeat` — recorded by a request before it and still open: the draft goes all the same; `kept` — not recorded, not known to be, or
   *  recorded before and closed since (the draft stays, with the words why); `before` — the service has no such route (404 with no words
   *  of its own): the way of before. `sig` — the draft it was made from (`draftSig`), `label` — its words in a line. The request goes
   *  under the draft's request_id, kept with the draft before it goes: the same draft sent again is the same record. A newer service
   *  says when the record was there before this request (`again: true`): one still open is the repeat — the draft goes, the record
   *  stands under the composer; one closed since — delivered, not delivered, removed — means nothing was written now: said so, the draft
   *  stays, and its request_id ends — the next press is a new message. A service from before `again` (it names no `bot_inbox`): a repeat
   *  whose answer is a closed record is taken the same way */
  async function sendInbox(b: Bot, content: unknown[], sig: string, label: string): Promise<'sent' | 'repeat' | 'kept' | 'before'> {
    const { rid, repeat } = ridOf(sig);
    if (!repeat) draftState.resend = { sig, rid, unsure: false };
    /** the request_id ends — unless the draft is another message already (it ended then, or is that message's own) */
    const over = () => { if (draftState.resend?.rid === rid) draftState.resend = null; };
    try {
      const raw = await agents.botInboxSend(b.id, { chat: id, content, request_id: rid });
      const e = entryOf(raw);
      const before = data.knows('bot_inbox') === true ? (raw as { again?: unknown } | null)?.again === true : repeat;
      over();
      if (e && before && !isOpen(e)) { data.noteInbox(e); draftState.error = againWords(e); errorWhole = { of: draftState.error, title: againWords(e, true) }; return 'kept'; }
      // (what did not reach the conversation's queue is said — it waits, or did not go; what did is in the queue or the feed already)
      if (e) { data.noteInbox(e); if (e.state !== 'queued' && e.state !== 'delivered') inboxSaid = { text: t('ib.saidSent', { n: shortNo(e.n), state: stateLine(e) }), bad: e.state === 'failed', quiet: true, of: { n: e.n, state: e.state, why: e.why } }; } else void data.loadBotInbox(b.id);
      return before ? 'repeat' : 'sent';
    } catch (err) {
      const st = (err as { status?: number }).status;
      // (no route of the inbox at the service: this message goes the way of before, and so does every next one — state.svelte.ts `noInboxRoute`)
      if (st === 404 && (err as Error).message === 'HTTP 404') { over(); data.noInboxRoute(); return 'before'; }
      if (err instanceof OfflineError || err instanceof TimeoutError || st == null || st >= 500) {
        // (the draft was written on while the request went: it is another message now, and sent again it is a new one — said so)
        if (draftState.resend?.rid === rid) draftState.resend = { sig, rid, unsure: true }; else draftState.error = t('ib.unsureWas', { text: label });
        return 'kept';
      }
      // (402 by a spending limit of the core says which by its word — `code`, `reason`; any other refusal — the service's words)
      over(); draftState.error = t('ib.refused', { why: stopWhy(err) ?? oneLine(msg(err), 300) }); return 'kept';
    }
  }
  // ---- "×" at the wake of a wait in the queue: the wait ends with the owner's reason, its wake goes and the clock does not put it
  // back. Only with the service's `bot_pause`: an adapter from before puts a wake taken out back within 15 s
  const canEnd = $derived(data.knows('bot_pause') === true);
  let endBusy = $state<string | null>(null);
  let endSaid = $state<{ id: string; text: string; bad: boolean } | null>(null);
  /** the wake whose "×" was pressed once: "End the wait?" stands in its place — the same "×" at the cards next to it takes the owner's
   *  own message out, this one ends the bot's wait for good; the second press ends it, Esc or the focus gone elsewhere put "×" back */
  let endArm = $state<string | null>(null);
  const endPress = (id: string, sure: boolean) => composerEl?.querySelector<HTMLElement>(`.qcard[data-queued="${CSS.escape(id)}"] [data-wait-end]${sure ? '[data-wait-end-sure]' : ''}`) ?? null;
  async function armEnd(id: string) {
    if (endBusy) return; endArm = id; endSaid = null;
    await tick(); endPress(id, true)?.focus();
  }
  async function disarmEnd(id: string, back: boolean) {
    if (endArm !== id || endBusy === id) return;
    endArm = null;
    if (back) { await tick(); endPress(id, false)?.focus(); }
  }
  async function endWait(q: QueuedItem) {
    const b = data.botOf(info); const w = q.bot_event?.wait;
    if (!b || typeof w !== 'number' || !Number.isSafeInteger(w) || w <= 0 || endBusy) return;
    endBusy = q.id; endSaid = null;
    try { const r = await agents.botWaitEnd(b.id, w, data.botItems[b.id]?.epoch ?? null); endSaid = { id: q.id, text: endedWords(r), bad: false }; data.botItemsChanged(b.id); await refresh(); }
    catch (e) { endSaid = { id: q.id, text: refusalWords(e, 'pz.x.adapter'), bad: true }; }
    finally { endBusy = null; endArm = null; }
    // (the press goes with the wake: the keyboard's focus is at what came of it — words in a live region that is always there, as on
    // the card)
    await tick(); composerEl?.querySelector<HTMLElement>('[data-wait-ended]')?.focus();
  }
  let scheduled = $state<Scheduled[]>([]);
  async function loadScheduled() { try { scheduled = (await agents.scheduled(project, id)).scheduled.filter(s => s.status === 'pending'); } catch {} }
  const hist = $derived(events.filter(e => e.kind === 'user' && !e.parent_tool_use_id && !e.bot_event && !e.from_bot && !e.item_answer && !taskNote(e)).map(e => readTalk(readFiles(withoutReportsNote(cleanUser(userText(e))).text).words).words).filter(Boolean));
  let histIdx = $state<number | null>(null);
  /** a message waits for its files: one more, a file, an edit has to wait for it — said so (`true`). Its words stand over the field meanwhile, and what is typed or said is kept for the next one (`typed`, `type`) */
  const held = (): boolean => { if (draftState.waits) toast(t('cf.first'), 'info'); return !!draftState.waits; };
  const typed = (): string => (draftState.waits ? draftState.next : draftState.text) ?? '', type = (words: string): void => { if (draftState.waits) draftState.next = words; else draftState.text = words; };
  let stood = ''; $effect(() => { const now = `${!!draftState.waits} ${draftState.files.length} ${draftState.images.length}`; if (now !== stood) { stood = now; void tick().then(autoGrow); } });
  $effect(() => { const kbd = new MutationObserver(() => { if (draftState.files.length || draftState.images.length) autoGrow(); }); kbd.observe(document.documentElement, { attributes: true, attributeFilter: ['data-kbd'] }); return () => kbd.disconnect(); });
  function startEdit(e: SessionEvent) {
    if (draftState.sending || held()) return; if (!draftState.editing) draftState.beforeEdit = { text: draftState.text, images: [...draftState.images], files: [...draftState.files] }; draftState.editing = { seq: e.seq };
    // (its files stand in the field with it: they lie in the workspace, and stay with the message unless they are taken off)
    const r = readFiles(withoutReportsNote(cleanUser(userText(e))).text); draftState.text = readTalk(r.words).words; draftState.images = []; files.laidBefore(DRAFT, r.files, here); tick().then(() => { autoGrow(); ta?.focus(); });
  }
  function cancelEdit() { if (draftState.sending || held()) return; draftState.editing = null; draftState.text = draftState.beforeEdit?.text ?? ''; draftState.images = draftState.beforeEdit?.images ?? []; draftState.files = draftState.beforeEdit?.files ?? []; draftState.beforeEdit = null; tick().then(autoGrow); }
  function forkAt(e: SessionEvent) { actions.fork({ project, kind: 'session', id }, e.seq); }
  /** Answer read-aloud: without a provider key — a hint to the settings */
  async function speakMsg(key: string, text: string) {
    if (!voice.settings) { try { await voice.load(); } catch {} }
    if (!voice.ready) { toast(t('voice.speakNotReady'), 'bad'); ui.section = 'settings'; ui.settingsTab = 'voice'; return; }
    try { await voice.speak(key, text); } catch (e) { voice.tell(e); }
  }
  async function unqueue(qid: string) { try { await api.sessionUnqueue(project, id, qid); await refresh(); return true; } catch (e) { draftState.error = msg(e); return false; } }
  /** a queued message: the owner's words, and the files that go with it — with what he has forwarded in a messenger behind them, as words too: taken back to the field it is not lost, and no fence is ever shown */
  const qparts = (q: { content: any }) => {
    const f = readFiles(Array.isArray(q.content) ? q.content.filter((b: any) => b.type === 'text').map((b: any) => b.text).join(' ') : String(q.content ?? '')), k = readTalk(f.words);
    return k.parts.length ? { ...f, words: [k.words, ...k.parts.filter((p) => p.kind === 'forwarded').map((p) => p.text)].filter(Boolean).join('\n\n') } : f;
  };
  const qtext = (q: { content: any }) => qparts(q).words;
  async function editQueued(q: { id: string; content: any }) {
    if (draftState.waits || draftState.sending || draftState.editing || draftState.text.trim() || draftState.images.length || draftState.files.length) { draftState.error = t('cmp.finishDraft'); return; }
    if (!await unqueue(q.id)) return; const r = qparts(q);
    draftState.text = r.words; files.laidBefore(DRAFT, r.files, here);
    draftState.images = (Array.isArray(q.content) ? q.content : []).filter((b: any) => b.type === 'image' && b.source?.type === 'base64').map((b: any, i: number) => ({ name: `image-${i + 1}`, type: b.source.media_type, data: b.source.data, url: `data:${b.source.media_type};base64,${b.source.data}` }));
    tick().then(() => { autoGrow(); ta?.focus(); });
  }
  /** Extra settings are available at any width; the main ones stay next to the field on a wide screen. */
  function moreMenu(el: HTMLElement) {
    menu.show(el, [
      { icon: 'shield', label: t('cmp.modeHint'), hint: adapter.modeLabel(modeValue, caps), on: () => showModes(el) },
      { icon: 'cpu', label: t('mk.entry'), hint: engNext ? chipSays : [adapter.modelLabel(info?.model, caps), (caps?.features?.effort ?? true) ? adapter.effortLabel(info?.effort) : '', routeNow ? t('mk.kind.' + routeNow) : ''].filter(Boolean).join(' · '), on: () => showPicker((caps?.features?.effort ?? true) ? 'effort' : 'search', el) },
      { sep: true },
      { icon: 'sparkles', label: t('cmp.skills') + (skillSel.length ? ` · ${skillSel.length}` : ''), on: () => skillsOpenToggle() },
      { icon: 'volume', label: t('voice.autoRead'), checked: voice.auto, on: () => voice.setAuto(!voice.auto) },
      ...(talkWay && !talkHere ? [{ icon: 'talk', label: t('talk.btn'), hint: talkWay === 'route' ? t('talk.menuNo', voiceOf(info?.agent)) : '', on: () => talkPress() }] : []),
      ...(caps?.mcp !== undefined && caps?.mcp !== null ? [{ icon: 'cpu', label: `MCP · ${caps.mcp}`, on: () => ui.openMcp(project) }] : []),
      ...(ctx ? [{ icon: 'cpu', label: t('cmp.contextDetails', { used: fmtTokens(ctx.used), window: fmtTokens(ctx.window), pct: ctx.pct }), on: () => setTimeout(() => ctxMenu(el), 80) }] : []),
      ...(cache ? [{ icon: 'refresh', label: t('cmp.cacheShort', { read: fmtTokens(cache.read), write: fmtTokens(cache.write) }), hint: cache.ttl ? `${cache.oneH ? t('cmp.cache1h') : t('cmp.cache5m')} · ${cacheLeft > 0 ? mmss(cacheLeft) : t('cmp.cacheExpired')}` : '', on: () => {} }] : []),
      ...(draftState.text.trim() && !draftState.editing && !draftState.waits ? [{ sep: true }, { icon: 'calendar', label: t('sched.btn'), ...(draftState.files.length ? { hint: t('cf.later'), disabled: true } : {}), on: () => setTimeout(() => schedMenu(el), 80) }] : []),
    ]);
  }
  function schedMenu(el: HTMLElement) {
    const body = draftState.text.trim(); if (!body) return;
    const at = (secs: number) => Math.floor(Date.now() / 1000) + secs;
    const tomorrow = () => { const d = new Date(); d.setDate(d.getDate() + 1); d.setHours(9, 0, 0, 0); return Math.floor(d.getTime() / 1000); };
    menu.show(el, [
      { header: true, label: t('sched.btn') },
      { icon: 'calendar', label: t('sched.in15'), on: () => schedule(at(15 * 60)) }, { icon: 'calendar', label: t('sched.in1h'), on: () => schedule(at(3600)) }, { icon: 'calendar', label: t('sched.in8h'), on: () => schedule(at(8 * 3600)) },
      { icon: 'calendar', label: t('sched.tomorrow'), on: () => schedule(tomorrow()) },
      { icon: 'edit', label: t('sched.custom'), on: () => { const v = window.prompt(t('sched.prompt')); if (!v) return; const ts = Date.parse(v.trim().replace(' ', 'T')); if (!ts) { draftState.error = t('sched.bad'); return; } schedule(Math.floor(ts / 1000)); } },
    ]);
  }
  async function schedule(atTs: number) {
    const body = draftState.text.trim(); if (!body || oldCommand(body)) return;
    try { const sm = await agents.scheduleCreate({ project, session: id, content: body, at: atTs }); draftState.text = ''; draftState.editing = null; tick().then(autoGrow); await loadScheduled(); toast(t('sched.created', { when: when(sm.at) })); } catch (e) { draftState.error = msg(e); }
  }
  async function unschedule(sid: string) { try { await agents.scheduleDelete(sid); await loadScheduled(); } catch (e) { draftState.error = msg(e); } }
  let log: HTMLDivElement;
  // A low screen: the conversation is laid out in width — the feed on the left the whole height, the composer and all that
  // stands under the feed in a column on the right — where the block holds both (300 px of the column, 240 of the feed). A card
  // of the canvas keeps its own layout.
  let chatEl = $state<HTMLDivElement | undefined>(undefined);
  let chatW = $state(0);
  // (a tabletop is laid out by its halves first, `lowerHalf`: the feed above the fold, the composer under it, a low window too)
  // (`viewport.side`: a window lower than 520 px. The taller low screen — an unfolded Fold lying, `viewport.short` alone — keeps the
  // field under the feed) (one read only has no field to stand beside the feed: the feed has the width)
  const sideLower = $derived(viewport.side && !readOnly && chatW >= 540 && !chatEl?.closest('.card') && fold.span !== 'tabletop');
  /** A tabletop: the upper half is for reading, the lower one for the hands. The conversation of the main area (not a card of the
   *  canvas) keeps its feed above the fold; the composer stands on the lower half (app.css, `data-lower`), and the agent's open
   *  requests at its top, out of the feed — a long one scrolls there, the field stays in sight. */
  const lowerHalf = $derived(fold.span === 'tabletop' && !!chatEl && !chatEl.closest('.card'));
  $effect(() => { const s = sideLower; untrack(() => onside?.(s)); });
  let composerFull = $state(false);
  // the composer alone is higher than the conversation's box — a waiting agent's in a narrow card of the canvas (app.css: such a card's
  // conversation scrolls only then; a box that scrolls cuts the pop-ups above the composer)
  let chatSpills = $state(false);
  let lastSeq = 0;
  // provider adapter (Claude Code / Codex): models, effort, modes, commands and tool labels differ
  let caps = $state<Caps | null>(null);
  const adapter = $derived(adapterFor(info?.agent));
  // The chat may change its engine in place. The changes the loaded feed has, oldest first; `eraSeq` — where the engine of now began (0 — no change is loaded:
  // all that is loaded is its own). What was said to an engine is read and named as that engine's (`adapterAt`); the counts, the limits, the pencil and the
  // fork are of the engine of now alone (`eraEvents`)
  const moves = $derived.by((): Moved[] => events.reduce<Moved[]>((l, e) => { const m = movedOf(e); if (m) l.push(m); return l; }, []));
  const eraSeq = $derived(moves.at(-1)?.seq ?? 0);
  /** the ends of processes that gave the chat to another engine: the divider after them says so */
  const gone = $derived.by(() => { const out = new Set<number>(); let to = false; if (moves.length) for (let i = events.length - 1; i >= 0; i--) { const e = events[i]; if (e.kind === 'system' && e.subtype === 'engine_switched') to = true; else if (to && e.kind === 'exit') out.add(e.seq); else if (e.kind === 'user' || e.kind === 'assistant' || e.kind === 'result') to = false; } return out; });
  const eraEvents = $derived(eraSeq ? events.filter(e => e.seq > eraSeq) : events);
  const adapterAt = (seq: number) => (moves.length ? adapterFor(engineAt(moves, seq, info?.agent)) : adapter);
  /** the bot this chat is the main one of: its engine is the bot's */
  const mainOf = $derived.by((): Bot | null => { const b = data.botOf(info); const here = id; return b && b.chat_session === here ? b : null; });
  /** a choice the owner has taken back while the workspace stands: the chat's record has it still, the bot's has not — the service takes it off once the
   *  workspace runs (agents/src/botaccount.rs) —, and its word of that is said in its place */
  const engUndone = $derived.by(() => { const x = mainOf ? engineSwitchOf(mainOf.engine_switch) : null; return x && x.chat === id && x.to === info?.agent && x.state === 'waits' && info?.engine_next ? x : null; });
  /** the engine the next message goes to */
  const engNext = $derived(engUndone ? null : engineNextOf(info));
  const nextAdapter = $derived(engNext ? adapterFor(engNext.agent) : null);
  // whether a message to this conversation's engine may carry a picture (agentd acp.rs `images_taken`): an engine that
  // said it takes none — DeepSeek Harness through the gate turns the whole message down — is offered no clip, no camera
  // and no paste. The engines that do not name it take pictures, as before
  const engineNow = $derived(info?.agent ?? (data.infoOf({ project, kind: 'session', id }) as SessionInfo | undefined)?.agent);
  const takesImages = $derived(engNext ? !picturesByWord(engNext.agent) : caps ? caps.features?.images !== false : !picturesByWord(engineNow));
  const noImagesWords = () => t('cmp.noImages', { name: (nextAdapter ?? adapter).name });
  // …and files of any kind, where the service lays them in the workspace: the clip is there whatever the engine takes, and a picture for one that takes none is a file like any other
  const anyFile = $derived(files.takesFiles());
  $effect(() => { if (anyFile && !takesImages && (caps || engNext) && draftState.images.length && draftState.waits?.how !== 'going') untrack(() => files.asFiles(DRAFT)); });
  // a message that waits for its files goes by itself, from chatFiles.svelte.ts: not while an engine is being chosen for it, and this chat is told when it has gone
  $effect(() => { const key = DRAFT; if (readOnly) return; return untrack(() => files.shows(key, { ready: async () => { const g = engGoing; if (g) { await g; if (engFailed) { files.callBack(key); return false; } } return !ui.engineAsk; }, went: () => { skillsLoad(); void tick().then(autoGrow); void refresh(); } })); });
  // a conversation of a retired engine (agentd engines.rs `RETIRED`): its history as usual, one line in place of the composer
  const retired = $derived(retiredOf(info?.agent));
  let ta = $state<HTMLTextAreaElement | undefined>(undefined);
  let attachmentInput = $state<HTMLInputElement | null>(null);
  let cameraInput = $state<HTMLInputElement | null>(null);
  let popup = $state<{ kind: 'cmd' | 'file'; items: { label: string; hint?: string; desc?: string; insert: string }[]; sel: number; start: number; end: number; loading?: boolean } | null>(null);
  let ctxProvider = $state<(Ctx & { era: number; agent: string }) | null>(null);
  let now = $state(Date.now());
  let ctxTimer: ReturnType<typeof setTimeout> | undefined;
  // journal: on open the end is shown right away (a replay without intermediate scrolls), we "stick" to the bottom
  // only while the reader is at the bottom; while reading history new events are counted and offered with a "down"
  // button
  let stick = $state(true);
  // the screen folds or unfolds: the message at the top of the feed stays there (fold.svelte.ts); and the field of an agent's request the
  // owner types in ("your own answer") keeps the focus and its selection while the card moves under the fold and back (`lowerAsks`)
  onMount(() => keepPlace(() => log, 'data-seq', () => stick));
  onMount(() => keepFocus(() => chatEl, 'data-request'));
  let positioningLog = false;
  let unread = $state(0);
  // A turn an event of the system began may end quietly — its adapter counts the turns that did not (`loud_ends` of the record): what such a
  // turn brings is held, not new, until it ends; a quiet end drops it — the "↓ N" of the feed and the number of "Chat" do not grow from it —,
  // any other end, the owner's word in it, the process gone let it be new, once (an answer the owner had before stays new). The turn is known
  // by the feed, whatever way its events came — live, a catch-up of the socket, the history read on opening in the middle of it or after a
  // reload: `evTurn` — the seq of the event that began it, 0 — none
  let evTurn = 0; let heldFresh = 0;
  /** …and the words such a turn says, to be read aloud (`voice.auto`): they wait for its end too — said when it ends not quietly, never when it
   *  ends quietly or told nowhere: its last words may be the quiet mark */
  let heldSpeech: string[] = [];
  /** a turn an event began is going, at an adapter that tells a quiet end: what it brings waits for its end */
  const holding = () => evTurn !== 0 && typeof info?.loud_ends === 'number';
  /** One event that came into the feed, any way (`live` — as it happens; a caught-up one and one of the history are neither new nor read
   *  aloud): the turn an event of the system began (its top-level `user` with `bot_event`, not `limit_over`), its end, the owner's word in
   *  it; what the event brings new — the number returned */
  function turnStep(e: SessionEvent, live: boolean): number {
    let fresh = 0;
    if (e.kind === 'user' && !e.parent_tool_use_id) {
      if (e.bot_event && e.bot_event.type !== 'limit_over') evTurn = e.seq;
      else if (!e.bot_event) fresh += letGo(true);
    }
    if (live && e.kind === 'assistant' && voice.auto && !e.local) { const ft = (e.content ?? []).filter((b: any) => b.type === 'text').map((b: any) => b.text ?? '').join('\n'); if (ft.trim()) { if (!holding()) speakLive(ft, turnGen, true); else if (heldSpeech.length < 50) heldSpeech.push(ft); } }
    // (a permission asked — a question of the agent is one too — waits for the owner: new at once, never held — a turn that asks ends only
    // after the answer —, and not new again at the end of its turn)
    if (live && (e.kind === 'task' || e.kind === 'user' || e.kind === 'assistant' || e.kind === 'history_truncated' || e.kind === 'permission_request')) { if (holding() && e.kind !== 'permission_request') heldFresh++; else fresh++; }
    // (a quiet end and the end of a turn told nowhere — `untold`, a job of the bot with "where the outcome goes: nowhere" — drop what the turn
    // held: the adapter counts neither in `loud_ends`) (the owner waited for the result and the bot gave the quiet mark — `unsaid`: what came is
    // read in its place)
    if (e.kind === 'result' && e.unsaid === true && heldSpeech.length) heldSpeech[heldSpeech.length - 1] = String(e.text ?? '');
    if (e.kind === 'result' || e.kind === 'exit' || e.kind === 'error' || e.kind === 'interrupt') fresh += letGo(!(e.kind === 'result' && (e.quiet === true || e.untold === true)));
    return fresh;
  }
  /** the turn held is over: what it held is new (`say`) or dropped — its words read aloud or not (as a turn of their own: the generation of
   *  the reading is the event that began it) */
  function letGo(say: boolean): number {
    const n = say ? heldFresh : 0; const words = say && voice.auto ? heldSpeech.join('\n') : ''; const gen = evTurn;
    heldFresh = 0; heldSpeech = []; evTurn = 0;
    if (words.trim()) speakLive(words, gen, true);
    return n;
  }
  /** a read of the history — on opening, after a reload, a tail taken in place of a replay — tells the turn by the feed: its events past
   *  `from`, in order (a turn held whose end is among them lets go of what it held, by its rule); what is new — the number returned */
  function followFeed(list: SessionEvent[], from: number): number { let n = 0; for (const e of list) if (e.seq > from) n += turnStep(e, false); return n; }
  /** Live answer text: `delta` chunks over WebSocket without the journal; cleared by a finished message */
  let live = $state('');
  let replayLeft = 0;
  let replayDone = false;
  const WINDOW = 150;
  /** How many journal events are loaded at a time (the tail); older ones — by the "show more" button in
   *  pages */
  // feed on the device: pages of PAGE events, a cache in IndexedDB, a lightweight replay
  const HISTORY = PAGE;
  /** The journal on the server is further ahead of the feed than this (events): what was missed is not replayed event by
   *  event — the last page is taken instead and the socket goes on from its end. What lies in between stays within
   *  reach: "show earlier" and scrolling up load it in pages, down to the first message. */
  const GAP = PAGE;
  let olderCount = $state(0);
  // the version of the journal a cached feed belongs to: the import parser's version and, once the journal was rewritten
  // without duplicates, the number of that rewrite — a cache taken from another version is dropped
  let importV: number | string | null = null;
  const jver = (i: { import_v?: number | null; journal_rev?: number | null } | null | undefined): number | string | null => (i?.journal_rev ? `${i.import_v ?? ''}/${i.journal_rev}` : (i?.import_v ?? null));
  let fromCache = $state(false); let cachedAt = $state(0); let verified = $state(false); let staleShown = $state(false); let offline = $state(false);
  let saveT: ReturnType<typeof setTimeout> | undefined;
  function scheduleSave(ms = 1500) { clearTimeout(saveT); saveT = setTimeout(saveCache, ms); }
  // $state.snapshot: rune proxies cannot be structured-cloned (DataCloneError in IndexedDB)
  function saveCache() { clearTimeout(saveT); if (events.length) void putChat(project, id, importV, $state.snapshot(events) as SessionEvent[]); }
  /** "Show whole": the full event from the server replaces the
   *  lightweight one */
  let expanded = $state<Set<number>>(new Set());
  async function expandEvent(seq: number) {
    try { const full = await api.sessionEvent(project, id, seq); events = events.map(e => (e.seq === seq ? full : e)); expanded = new Set([...expanded, seq]); scheduleSave(); } catch (e) { toast(msg(e), 'bad'); }
  }
  let showAll = $state(false);
  /** what an engine was given of the chat, by the number of the event that says so and its moment (an edit of a message gives the numbers after it to other events):
   *  the feed carries only its length, the text is read when it is opened — again when it did not come */
  let recaps = $state<Record<number, { ts: number; text?: string; err?: string }>>({});
  async function readRecap(seq: number, ts: number) { const was = recaps[seq]; if (was?.ts === ts && was.text) return; delete recaps[seq]; try { recaps[seq] = { ts, text: String((await api.sessionEvent(project, id, seq))?.data?.text ?? '') || t('bp.recap.none') }; } catch (e) { recaps[seq] = { ts, err: msg(e) }; } }
  let loadingOlder = $state(false);
  async function loadOlder() {
    if (loadingOlder) return; loadingOlder = true;
    const from = Math.max(0, olderCount - HISTORY); const before = log?.scrollHeight ?? 0;
    try { const older = await api.sessionEvents(project, id, from, olderCount, true); if (older.length) { events = [...older.filter(o => o.seq <= olderCount), ...events]; olderCount = from; showAll = true; await tick(); if (log) log.scrollTop += log.scrollHeight - before; } else olderCount = 0; } catch (e) { draftState.error = msg(e); } finally { loadingOlder = false; }
  }
  // subagent messages (parent_tool_use_id) fold under the Agent call card and do not go into the main feed
  const top = $derived(events.filter(e => !e.parent_tool_use_id));
  const subs = $derived.by(() => { const m: Record<string, SessionEvent[]> = {}; for (const e of events) if (e.parent_tool_use_id && (e.kind === 'assistant' || e.kind === 'tool_result')) (m[e.parent_tool_use_id] ??= []).push(e); return m; });
  // The window is counted in rows, not in events. Many events draw nothing of their own — tool results live inside the call's
  // card, statuses and process marks are not shown — and a journal can end with hundreds of them in a row (a long turn, or
  // results picked up from the provider journal). Counted in events, such a tail filled the whole window and the feed opened
  // empty, with only the "show earlier" button.
  const ROW_KINDS = new Set(['user', 'assistant', 'permission_request', 'permission_result', 'history_truncated', 'forked', 'task', 'result', 'exit', 'interrupt', 'error', 'model', 'permission_mode', 'effort', 'thinking', 'tier', 'cache_ttl']);
  const SYSTEM_ROWS = new Set(['permission_denied', 'agent_note', 'agentd_restart', 'recap_sent', 'provider_error', 'thread_restarted', 'engine_switched']);
  /** a line about a bot's task (`system/bot_item`) is a row when this app tells its kind: the question, the answer and the
   *  wait come with their parts, and until then draw nothing — and take no place of the window */
  const itemRow = (e: SessionEvent) => e.kind === 'system' && (e as any).subtype === 'bot_item' && FEED_OPS.has(String((e as any).data?.op));
  // a request of the bot to the host (`system/bot_request`) is a row — one a request: its outcome completes the line of its `asked`
  // (botRequests.ts `pairRequests`) —, only with a service that has the requests
  const reqOn = $derived(data.knows('bot_requests') === true);
  const reqPairs = $derived(pairRequests(events));
  /** The quiet ends of the turns of the feed (`result` with `quiet: true`): the last text a turn said before it — the quiet mark, by its place, never by its
   *  words (the adapter alone reads them) — by the message and its block, and the results of the turns that said and did nothing else (a text, a line of a
   *  task or of a request, a worker started): their line is "Nothing to report". A turn whose quiet mark the adapter did not take, for the owner waits for
   *  the result (`unsaid: true`) — its mark is not shown either, what came stands in its place */
  const quietTurns = $derived.by(() => {
    const mark = new Map<number, number>(); const bare = new Set<number>(); const evs = events; let start = 0;
    for (let i = 0; i < evs.length; i++) {
      const e = evs[i]; if (e.kind !== 'result') continue;
      if (e.quiet === true || e.unsaid === true) {
        let found = false; let did = e.unsaid === true;
        for (let j = i - 1; j >= start; j--) {
          const x = evs[j];
          if (x.kind === 'assistant' && !x.parent_tool_use_id) {
            const bl = (x.content ?? []) as any[];
            for (let k = bl.length - 1; k >= 0; k--) {
              const b = bl[k];
              if (b?.type === 'text' && String(b.text ?? '').trim()) { if (!found) { found = true; mark.set(x.seq, k); } else did = true; }
              else if (b?.type === 'tool_use' && botTool(b.name) === 'start_worker') did = true;
            }
          } else if (x.kind === 'system' && (x.subtype === 'bot_item' || x.subtype === 'bot_request')) did = true;
        }
        if (!did) bare.add(e.seq);
      }
      start = i + 1;
    }
    return { mark, bare };
  });
  const reqRow = (e: SessionEvent) => e.kind === 'system' && (e as any).subtype === 'bot_request' && reqOn && reqPairs.lines.has(e.seq);
  // a conversation by voice: a row where it began, and what was said — as messages, where it was said; the row folds them. What is being said this moment
  // is there too. The change of the agent's process for it and back is no news of the chat (`exit` with `quiet`)
  const pieces = $derived(talk.ws === project && talk.session === id ? [talk.pieces.owner, talk.pieces.voice] : []);
  const talks = $derived(talksOf(events, info ? !!info.voice_call : undefined, Date.now(), pieces));
  let foldedTalks = $state(new Set<number>());
  const foldTalk = (seq: number) => { const s = new Set(foldedTalks); if (!s.delete(seq)) s.add(seq); foldedTalks = s; };
  const talkLines = $derived(placed(talks, top, foldedTalks));
  const talkHere = $derived(talk.is(project, id));
  $effect(() => { void talk.telling?.shown; void pieces; if (talkHere) untrack(() => { if (stick) void scroll(); }); });
  const drawsRow = (e: SessionEvent) => (ROW_KINDS.has(e.kind) && !(e.kind === 'task' && work.hidden.has(e.task_id)) && !(e.kind === 'exit' && (e.quiet === true || gone.has(e.seq)))) || talks.has(e.seq) || talkLines.has(e.seq) || (e.kind === 'system' && SYSTEM_ROWS.has((e as any).subtype)) || itemRow(e) || reqRow(e);
  const windowed = $derived.by(() => {
    if (showAll) return top;
    let rows = 0, i = top.length;
    while (i > 0 && rows < WINDOW) { i--; if (drawsRow(top[i])) rows++; }
    return i === 0 ? top : top.slice(i);
  });
  // ---------- what of it the owner has read, on whichever device (readMarks.svelte.ts `Reading`)
  const mine = $derived(data.infoOf({ project, kind: 'session', id }) as SessionInfo | null);
  const markKey = $derived(!readOnly && numbered(mine ?? info) ? chatKey(project, id) : null);
  /** Line by line, where the answers ended: the adapter puts their number on it (`answers`); before the first such line — and with an adapter of before — the ends of the turns that were told to him. `cut` — no end: an edit has
   *  cut the feed here */
  function endings(): { seq: number; ts: number; cut: boolean }[] {
    const out: { seq: number; ts: number; cut: boolean }[] = []; let counted = false, said = false;
    for (const e of events) {
      if (e.parent_tool_use_id) continue; if (e.kind === 'user' || e.kind === 'assistant') said = true;
      const own = typeof e.answers === 'number', cut = own && e.kind === 'history_truncated'; if (!own && (counted || !(e.kind === 'error' || (e.kind === 'result' && e.quiet !== true && e.untold !== true && !e.stopped && (e.num_turns !== 0 || e.is_error))))) continue;
      // (the first line with a number stands behind the `result` of its own turn)
      if (own && !cut && !counted && !said) out.pop();
      out.push({ seq: e.seq, ts: e.ts, cut }); counted ||= own; said = false;
    }
    return out;
  }
  /** his own message: the news begins behind it */
  const his = (e: SessionEvent) => e.kind === 'user' && !e.bot_event && !e.from_bot && !taskNote(e);
  function newsAt(f: Fresh): Edge | 'above' | null {
    const ends = endings(); let edge = f.from;
    if (!edge) { const l = ends.filter((e) => !e.cut), k = l.length - f.new - 1; if (k < 0 && olderCount > 0) return 'above'; edge = k < 0 ? 0 : l[k].seq; }
    if (olderCount > 0 && (events[0]?.seq ?? 0) > edge + 1) return 'above';
    // (his own word before the first of them: the news is what answers it. The service knows the line of a message that went at once; one that waited in the queue — of an edit always — has its line later)
    const first = ends.find((x) => !x.cut && x.seq > edge)?.seq ?? Infinity; edge = events.findLast((e) => e.seq > edge && e.seq < first && !e.parent_tool_use_id && his(e))?.seq ?? edge;
    const e = events.find((e) => e.seq > edge && !e.parent_tool_use_id && drawsRow(e) && !his(e)); return e ? { seq: e.seq, ts: ends.find((x) => !x.cut && x.seq >= e.seq)?.ts ?? e.ts } : null;
  }
  const reading = new Reading({
    key: () => markKey, box: () => log,
    // (the tree lies over the chat on a narrow screen)
    here: () => looked && !covered && !(ui.popen && ui.isNarrow),
    ready: () => events.length > 0 && (verified || offline), last: () => lastSeq, atEnd: () => stick, busy: () => working || status === 'waiting',
    // (0 — it has had none that were counted, and he has put it aside: its end is the end of the feed)
    end: (f) => (lastSeq >= (f.end ?? 0) ? f.end || lastSeq : null),
    foot: (end) => footOf(log, '[data-seq]', (e) => Number(e.dataset.seq), end), first: newsAt,
  });
  $effect(() => { void [marks.of(markKey), marks.told, looking.on, looked, covered, ui.popen, events.length, verified, offline, stick]; reading.soon(); });
  onDestroy(() => reading.gone());
  // (a feed held at its end stays there when the line comes into it)
  $effect(() => { if (reading.line) untrack(() => { if (stick) void scroll(); }); });
  /** …with the line "New since 14:02" before the first row he has not seen, if that is among them */
  const visible = $derived.by(() => {
    const at = reading.line, i = at ? windowed.findIndex((e) => e.seq >= at.seq) : -1;
    return !at || i < 0 || windowed[i].seq !== at.seq ? windowed : [...windowed.slice(0, i), { kind: 'new_line', seq: at.seq - .5, ts: at.ts } as SessionEvent, ...windowed.slice(i)];
  });
  /** "↑ Go to new since …": the line comes to the top of the feed, with a little of what stands over it. Further up than what is loaded, page after page is read
  until it is here */
  async function toNew() {
    for (let i = 0; i < 60 && reading.far && olderCount > 0; i++) { const was = olderCount; await loadOlder(); reading.now(); if (olderCount === was) break; }
    const line = () => log?.querySelector<HTMLElement>('[data-new-line]'); if (!line()) { showAll = true; await tick(); } const el = line(); if (!el || !log) return;
    stick = false; log.scrollTop += el.getBoundingClientRect().top - log.getBoundingClientRect().top - 40; reading.there();
  }
  /** the requests another device of his has answered: their cards say so */
  const elsewhere = $derived(new Map(events.filter((e) => e.kind === 'permission_result' && typeof e.by === 'string' && e.by && e.by !== deviceId()).map((e) => [e.request_id as string, e])));
  /** Rows above the window (the label of the "show earlier" button) */
  const hiddenCount = $derived.by(() => { let n = 0; const cut = top.length - windowed.length; for (let i = 0; i < cut; i++) if (drawsRow(top[i])) n++; return n; });
  /** The loaded tail may hold few rows or none: older pages are pulled until the feed has something to show — quietly, the
   *  reader stays where they are (at the bottom on open). */
  const MIN_ROWS = 40;
  let filling = false;
  async function fillRows() {
    if (filling) return; filling = true;
    try {
      for (let n = 0; n < 8 && olderCount > 0 && events.reduce((k, e) => k + (!e.parent_tool_use_id && drawsRow(e) ? 1 : 0), 0) < MIN_ROWS; n++) {
        const from = Math.max(0, olderCount - HISTORY);
        const older = await api.sessionEvents(project, id, from, olderCount, true);
        events = [...older.filter(o => o.seq <= olderCount), ...events]; olderCount = from;
      }
      await tick(); scroll();
    } catch {} finally { filling = false; }
  }
  // the same note several times in a row (one line of text repeated by the core) is shown once, at its last place, with a
  // counter: 0 — this one is absorbed by the next, otherwise the length of the run that ends here
  const noteKey = (e: any) => (e?.kind === 'system' && e.subtype === 'agent_note' ? String(e.data?.message ?? '') : null);
  /** a note's words as the feed shows them: the platform's notes (the budget of a conversation) run past 300 characters
   *  — up to 600 whole, a longer one cut with an ellipsis */
  const noteWords = (e: any) => { const m = [...withoutTalk(withoutFiles(String(e?.data?.message ?? '')))]; return m.length > 600 ? `${m.slice(0, 600).join('')}…` : m.join(''); };
  function noteRepeat(i: number): number {
    const k = noteKey(visible[i]); if (k === null) return 1;
    if (noteKey(visible[i + 1]) === k) return 0;
    let n = 1; while (i - n >= 0 && noteKey(visible[i - n]) === k) n++;
    return n;
  }
  // jump to a message from search: load the history up to seq, show the whole window, scroll and highlight
  async function focusSeq(seq: number) {
    for (let i = 0; i < 60; i++) { const first = events[0]?.seq ?? 0; if (first <= seq || olderCount === 0) break; await loadOlder(); }
    showAll = true; await tick(); if (!readOnly) await new Promise((r) => setTimeout(r, 80));
    // (a late answer in a room is known by its end, which is no row of the feed: the last row before it)
    const el = (log?.querySelector(`[data-seq="${seq}"]`) ?? (readOnly ? [...(log?.querySelectorAll<HTMLElement>('[data-seq]') ?? [])].findLast((x) => Number(x.dataset.seq) <= seq) : null) ?? null) as HTMLElement | null;
    if (el) { stick = false; el.scrollIntoView({ block: 'center' }); el.classList.add('hit'); setTimeout(() => el.classList.remove('hit'), 3000); }
  }
  // (a bot's place in a room, is opened at an answer: at once, but not before its journal is here, however long that takes)
  const feedHere = $derived(!readOnly || ((verified || offline) && events.length > 0));
  $effect(() => { const f = ui.focusSeq, here = feedHere; if (!f || f.id !== id || !here) return; const seq = f.seq; const h = setTimeout(() => { ui.focusSeq = null; void focusSeq(seq); }, readOnly ? 0 : 300); return () => clearTimeout(h); });
  // background work after a turn is read by subagents.ts — `work`, below `working`
  async function stopTask(taskId: string) { try { await api.sessionTaskStop(project, id, taskId); return true; } catch (e) { draftState.error = msg(e); return false; } }
  /** Service messages the CLI slips into the conversation as user messages: <task-notification> after a background
   * task (result, tool calls, duration) — its own line instead of raw XML; <system-reminder> is cut out. */
  const userText = (e: SessionEvent) => (e.content ?? []).filter((b: any) => b.type === 'text').map((b: any) => String(b.text ?? '')).join('\n');
  const cleanUser = (s: string) => s.replace(/<system-reminder>[\s\S]*?<\/system-reminder>/g, '').trim();
  /** The text of a user message as the feed shows it: a bot's message without the line that names the bot for the engine
   *  — the portrait and the name above it say that */
  const userBody = (e: SessionEvent, text: string | undefined) => (e.from_bot ? withoutBotHead(cleanUser(text ?? '')) : cleanUser(text ?? ''));
  function taskNote(e: SessionEvent): { status: string; summary: string; result: string; meta: string; id: string } | null {
    const text = userText(e); if (!/^\s*<task-notification>/.test(text)) return null;
    const tag = (n: string) => text.match(new RegExp(`<${n}>([\\s\\S]*?)<\\/${n}>`))?.[1]?.trim() ?? '';
    const tools = tag('tool_uses'), ms = Number(tag('duration_ms') || 0);
    const meta = [tools ? `${tools} tools` : '', ms ? (ms >= 60000 ? `${Math.round(ms / 60000)} ${t('rt.min')}` : `${Math.round(ms / 1000)} s`) : ''].filter(Boolean).join(' · ');
    return { status: tag('status'), summary: tag('summary'), result: tag('result') || tag('output') || '', meta, id: tag('task-id') || tag('task_id') };
  }
  /** Tasks that already have a <task-notification> note in the feed: their system lines "task stopped/finished" are not duplicated */
  const notedTasks = $derived.by(() => { const s = new Set<string>(); for (const e of events) { if (e.kind !== 'user') continue; const n = taskNote(e); if (n?.id) s.add(n.id); } return s; });
  /** Claude Code rule suggestion for a permission request: Bash(git diff:*), Read… */
  const ruleOf = (e: SessionEvent): string => ((e.suggestions ?? []) as any[]).flatMap(s => (s?.rules ?? []) as any[]).map(r => (r.ruleContent ? `${r.toolName}(${r.ruleContent})` : r.toolName)).filter(Boolean).join(', ');
  /** a request his other device has answered */
  const elseWords = (e: SessionEvent) => t(e.behavior !== 'allow' ? 'rd.denied' : e.tool_name === 'AskUserQuestion' ? 'rd.answered' : 'rd.allowed');
  const scopeLabel = (s?: string | null) => (s === 'session' ? t('perm.scopeSession') : s === 'user' ? t('perm.scopeUser') : t('perm.scopeProject'));
  function rememberMenu(el: HTMLElement, e: SessionEvent) {
    const rule = ruleOf(e);
    menu.show(el, [
      { header: true, label: rule ? `${t('perm.rule')}: ${rule}` : t('perm.remember') },
      { icon: 'zap', label: t('perm.scopeSession'), on: () => answer(e, 'allow', { remember: true, scope: 'session' }) },
      { icon: 'folder', label: t('perm.scopeProject'), on: () => answer(e, 'allow', { remember: true, scope: 'project' }) },
      { icon: 'key', label: t('perm.scopeUser'), on: () => answer(e, 'allow', { remember: true, scope: 'user' }) },
    ]);
  }
  // The whole history is within reach by scrolling: near the top the next chunk comes by itself — first the rows already
  // loaded but folded away, then older pages from the server, down to the first message. Only a scroll upwards asks for it
  // (not the feed being put in place on open, and not a feed shorter than the screen).
  let lastTop = 0;
  // A turn of the phone, the conversation laid out in width and back, the keyboard: the feed's box changes. A feed held at its end
  // stays at its end and held — the scroll the relayout itself brings (the end moved away, the browser's anchoring) is not the
  // owner's and does not let it go; a feed the owner read up stays where the browser keeps it. Seen both from the box
  // (ResizeObserver, below) and from a scroll event that comes before it.
  let logBox = '';
  function keepEnd(): boolean {
    if (!log) return false;
    const box = `${log.clientWidth}x${log.clientHeight}`; if (box === logBox) return false;
    logBox = box; if (stick && !positioningLog) log.scrollTop = log.scrollHeight;
    lastTop = log.scrollTop; return true;
  }
  onMount(() => { if (!log) return; const ro = new ResizeObserver(() => { keepEnd(); reading.soon(); }); ro.observe(log); return () => ro.disconnect(); });
  function onLogScroll() {
    reading.soon();
    if (!log || positioningLog || keepEnd()) return;
    const top = log.scrollTop; const up = top < lastTop; lastTop = top;
    const atBottom = log.scrollHeight - top - log.clientHeight < 48; if (atBottom !== stick) stick = atBottom; if (atBottom) unread = 0;
    if (up && top < 240 && !loadingOlder && log.scrollHeight > log.clientHeight + 240) { if (hiddenCount > 0) void showEarlier(); else if (olderCount > 0) void loadOlder(); }
  }
  async function showEarlier() { const before = log?.scrollHeight ?? 0; showAll = true; await tick(); if (log) log.scrollTop += log.scrollHeight - before; }
  function jumpDown() { stick = true; unread = 0; scroll(); }
  const msg = (e: unknown) => (e instanceof Error ? e.message : String(e));

  onMount(() => {
    let ws: WebSocket | null = null; let closed = false; let retry = 0; let reconnectT: ReturnType<typeof setTimeout> | null = null; let lastMsgAt = 0;
    // the network came back or the tab is visible again — reconnect right away, not after the
    // 1…15 s pause
    const kick = () => {
      if (closed) return;
      if (conn === 'live') {
        // the socket counts as alive — check with a ping: no frame within 5 s (half-open after a network change) — close, onclose reconnects
        // without a pause
        const sock = ws; if (!sock || sock.readyState !== WebSocket.OPEN) return;
        const before = lastMsgAt; try { sock.send('{"kind":"ping"}'); } catch {}
        setTimeout(() => { if (ws === sock && lastMsgAt === before) { retry = 0; try { sock.close(); } catch {} } }, 5000);
        return;
      }
      if (reconnectT) { clearTimeout(reconnectT); reconnectT = null; }
      retry = 0;
      if (ws && ws.readyState === WebSocket.CONNECTING) return;
      if (ws) { const old = ws; ws = null; old.onclose = null; old.onmessage = null; old.onerror = null; try { old.close(); } catch {} }   // the old socket must not schedule its own reconnect
      connect();
    };
    const onOnline = () => kick(); const onVisible = () => { if (document.visibilityState === 'visible') kick(); };
    window.addEventListener('online', onOnline); document.addEventListener('visibilitychange', onVisible);
    // (a bot's conversation whose workspace takes no message is not connected to: once the tree says it runs, at once)
    reconnect = kick;
    loadScheduled(); const schedT = setInterval(loadScheduled, 30000);
    // history — with one HTTP request (thousands of events in one render, no frame-by-frame "fast-forward"), WebSocket —
    // only live
    (async () => {
      // 1. the device cache: instant rendering unless the hub snapshot says the journal was rebuilt or is
      // shorter
      try {
        const cached = await getChat(project, id);
        const snap = data.infoOf({ project, kind: 'session', id }) as SessionInfo | undefined;
        // a cache the journal has run far ahead of is not drawn at all: the fresh tail comes with the next request
        if (cached && !closed && (!snap || (jver(snap) === cached.import_v && (snap.last_seq ?? 0) >= cached.last_seq && (snap.last_seq ?? 0) - cached.last_seq <= GAP))) {
          events = cached.events; lastSeq = cached.last_seq; olderCount = Math.max(0, cached.first_seq - 1); importV = cached.import_v; fromCache = true; followFeed(cached.events, 0);
          cachedAt = cached.events[cached.events.length - 1]?.ts ?? cached.saved_at; replayDone = true; await tick(); scroll();
          setTimeout(() => { if (!verified) staleShown = true; }, 1000);   // the "as of …" mark — only if the reconciliation drags on
        }
      } catch {}
      // 2. reconciliation with the server: import_v and last_seq; without a cache — the
      // last page (lite)
      try {
        const r = await api.sessionGet(project, id); info = r.info; if (r.caps) caps = r.caps;
        const srvLast = r.info.last_seq ?? 0; const srvImport = jver(r.info);
        if (fromCache && (srvImport !== importV || srvLast < lastSeq)) { fromCache = false; void delChat(project, id); events = []; lastSeq = 0; olderCount = 0; replayDone = false; evTurn = 0; heldFresh = 0; heldSpeech = []; }
        // no cache, or the journal is more than a page ahead of it (a long work from another device): the last page
        if (!fromCache || srvLast - lastSeq > GAP) await takeTail(srvLast);
        importV = srvImport; verified = true; staleShown = false; offline = false; scheduleSave();
        void fillRows();
      } catch (e) {
        if (String(msg(e)).includes('404')) { void delChat(project, id); }
        else if (fromCache) { offline = true; staleShown = true; }
      }
      connect();
    })();
    /** The last page of the journal instead of what the feed holds: one request, one render. Older events — the gap between
     *  the old feed and this page included — load by "show earlier" and by scrolling up. */
    async function takeTail(srvLast: number): Promise<boolean> {
      const from = Math.max(0, srvLast - HISTORY);
      const list = await api.sessionEvents(project, id, from, undefined, true);
      if (closed || !list.length) return false;
      inbox = []; inboxReplay = false; replayLeft = 0;
      // (the turn an event began, by the feed: opened in the middle of it, after a reload, a replay taken as a tail)
      const told = followFeed(list, lastSeq);
      events = list; lastSeq = list[list.length - 1].seq; olderCount = from; showAll = false; live = ''; unread = 0; stick = true; fromCache = false; replayDone = true;
      await tick(); scroll(); scheduleSave();
      if (told) onfresh?.(told);
      return true;
    }
    // Journal events from the socket are applied in batches: live ones once a frame, the replay of what was missed — in one
    // go when its last event has come. Applied one by one, every frame of the socket recounted the whole feed: a thousand
    // missed events took half a minute on a phone and looked like the history being fast-forwarded.
    let inbox: SessionEvent[] = []; let inboxReplay = false; let flushRaf = 0; let flushT: ReturnType<typeof setTimeout> | undefined; let tailFails = 0;
    function flush() {
      if (flushRaf) { cancelAnimationFrame(flushRaf); flushRaf = 0; } clearTimeout(flushT); flushT = undefined;
      if (!inbox.length) return;
      const list = inbox; const replayed = inboxReplay; inbox = []; inboxReplay = false;
      add(list, replayed);
    }
    function enqueue(e: SessionEvent) {
      inbox.push(e);
      if (replayLeft > 0) {
        // the replay: wait for its last event; if the frames stall, show what has come after a couple of seconds
        inboxReplay = true; replayLeft--;
        if (replayLeft === 0) flush(); else if (!flushT) flushT = setTimeout(flush, 2000);
        return;
      }
      // a frame of the screen when the page is visible; a timer besides, for a page in the background where frames stop
      if (!flushRaf) flushRaf = requestAnimationFrame(flush);
      if (!flushT) flushT = setTimeout(flush, 250);
    }
    function connect() {
      if (closed) return;
      // a bot's conversation whose workspace does not run: there is nothing to connect to — what the owner writes goes to the host's
      // inbox, and the feed the device keeps is shown; the socket comes once the tree says the workspace runs (`reconnect`)
      if (untrack(() => wsDown && !wsRunning)) { conn = 'lost'; return; }
      flush(); replayLeft = 0;
      conn = 'connecting';
      // a refused address (api.guardUrl) is not retried: the id will not change
      let sock: WebSocket; try { sock = new WebSocket(api.sessionWsUrl(project, id, lastSeq, true)); } catch (e) { conn = 'lost'; draftState.error = msg(e); return; }
      ws = sock;
      sock.onopen = () => { if (ws !== sock) return; retry = 0; connectedOnce = true; conn = 'live'; lastMsgAt = Date.now(); };
      sock.onmessage = (ev) => {
        if (ws !== sock) return;
        lastMsgAt = Date.now();
        let m: any; try { m = JSON.parse(ev.data); } catch { return; }
        // the live text follows the journal in the order the frames came: events still waiting for their frame go first
        if (m.kind === 'delta') { flush(); if (m.reset) live = ''; if (m.text) live += m.text; if (stick) scroll(); return; }
        if (m.kind === 'hello') {
          info = m.info; verified = true; staleShown = false; offline = false;
          // The server is about to replay more than a page of missed events (the device was away while the work went on
          // elsewhere). This socket is dropped before they come; the last page is taken over HTTP and a new socket
          // continues from its end.
          // (If the page cannot be had twice in a row, the replay is taken as it comes — in one batch.)
          if ((m.replay ?? 0) > GAP && tailFails < 2) {
            ws = null; sock.onclose = null; sock.onmessage = null; sock.onerror = null; try { sock.close(); } catch {}
            const again = () => { if (closed) return; tailFails++; conn = 'lost'; if (reconnectT) clearTimeout(reconnectT); reconnectT = setTimeout(() => { reconnectT = null; connect(); }, Math.min(1000 * 2 ** retry++, 15000)); };
            takeTail(m.info?.last_seq ?? lastSeq + m.replay).then((ok) => { if (closed) return; if (ok) { tailFails = 0; retry = 0; void fillRows(); connect(); } else again(); }, again);
            return;
          }
          tailFails = 0;
          replayLeft = m.replay ?? 0; if (!replayLeft) { replayDone = true; scroll(); } refresh(); scheduleCtx(); return;
        }
        if (m.kind === 'pong') return;
        if (m.kind === 'lagged') { api.sessionEvents(project, id, lastSeq, undefined, true).then(l => add(l, true)).catch(() => {}); return; }
        enqueue(m);
      };
      sock.onclose = () => { if (closed || ws !== sock) return; flush(); conn = 'lost'; if (fromCache && !verified) { offline = true; staleShown = true; } if (reconnectT) clearTimeout(reconnectT); reconnectT = setTimeout(() => { reconnectT = null; connect(); }, Math.min(1000 * 2 ** retry++, 15000)); };
      sock.onerror = () => { try { sock.close(); } catch {} };
    }
    /** `replayed` — events that were missed and are being caught up: they are not read aloud and are not "new" for the
     *  reader; only what happens live is. */
    function add(list: SessionEvent[], replayed = false) {
      let changed = false, fresh = 0, plan = false;
      // after an edit the journal numbering rolls back: the history_truncated mark is accepted with any seq and the feed
      // is cut by it
      for (const e of list) {
        if (!(e.seq > lastSeq || e.kind === 'history_truncated')) continue;
        if (e.kind === 'history_truncated') { events = events.filter(x => x.seq <= e.at); }
        events.push(e); lastSeq = e.seq; changed = true;
        if (e.kind === 'assistant') born.set(e.seq, Date.now());
        if (e.kind === 'assistant' || e.kind === 'result' || e.kind === 'exit' || e.kind === 'user') live = '';
        if (e.kind === 'queued' || e.kind === 'unqueued') refreshSoon();
        // the note that the conversation waits for one of its bot's slots comes next to `queued`, in either order, and once more when the
        // conversation gives its slot up after its own turn: the session's info is read then too …and so is it at the note of the owner's
        // pause put or lifted (the common chat's; the record's word changes) …and at the note of the core's spending stop put or lifted and of
        // a new sign-in taken (its `account_next` goes) …and at any while a choice of another engine waits: it may say that the change could
        // not be made, and the choice is gone
        if (e.kind === 'system' && e.subtype === 'agent_note' && (engNext || e.data?.waits_for || typeof e.data?.paused === 'boolean' || typeof e.data?.host_limit === 'boolean' || (e.data?.account && typeof e.data.account === 'object'))) refreshSoon();
        if (e.kind === 'user' && !e.parent_tool_use_id) plan = true;
        if (e.kind === 'user' || e.kind === 'queued') files.seen(DRAFT, e.kind === 'user' ? e.content : e.item?.content, e.seq);
        // (a reply of the voice comes whole as it begins to be said: the feed shows it at the pace of the voice)
        if (!replayed && replayDone && e.kind === 'voice_talk' && e.who === 'voice' && typeof e.text === 'string' && !heldBack(e)) talk.recite(project, id, e.seq, e.text.trim());
        // (a line of a request — the bot's ledger of the requests, while "Work" shows it, is read again; a newer service tells of the
        // row itself — the hub's `bot_request` reads it, the line would read it twice)
        if (!replayed && e.kind === 'system' && e.subtype === 'bot_request' && ownBot && !data.requestEvents()) data.requestsChanged(ownBot.id);
        // (the turn an event began, what it holds and what is new — by every event of the feed, a caught-up one too)
        fresh += turnStep(e, !replayed);
      }
      if (fresh) onfresh?.(fresh);
      if (!changed) return;
      if (!replayed && replayDone) reading.live();
      if (plan && scheduled.length) loadScheduled();
      scheduleSave();
      // a replay: one update and one scroll when it ends; live events — a scroll only if the reader is at the bottom
      if (replayed) { if (!stick) unread += fresh; if (replayLeft === 0) { replayDone = true; refresh(); scheduleCtx(); } scroll(); return; }
      if (!replayDone) { replayDone = true; refresh(); scheduleCtx(); scroll(); return; }
      if (list.some(e => (e.kind === 'system' && e.subtype === 'engine_switched') || e.kind === 'status' || e.kind === 'voice_call' || e.kind === 'result' || e.kind === 'exit' || e.kind === 'init' || e.kind === 'initialized' || e.kind === 'model' || e.kind === 'effort' || e.kind === 'permission_mode')) refresh();
      if (list.some(e => e.kind === 'result' || e.kind === 'initialized')) scheduleCtx();
      if (stick) scroll(); else unread += fresh;
    }
    // ping every 25 s; silence watchdog: a missed pong (40 s without frames by the next tick) means a half-open socket, close it to reconnect
    const ping = setInterval(() => { if (ws?.readyState !== WebSocket.OPEN) return; if (Date.now() - lastMsgAt > 40000) { retry = 0; try { ws.close(); } catch {} return; } ws.send('{"kind":"ping"}'); }, 25000);
    const tick10 = setInterval(() => (now = Date.now()), 10000);
    const onHide = () => { if (document.visibilityState === 'hidden') saveCache(); };
    document.addEventListener('visibilitychange', onHide);
    return () => { closed = true; clearInterval(schedT); clearInterval(ping); clearInterval(tick10); clearTimeout(ctxTimer); if (reconnectT) clearTimeout(reconnectT); window.removeEventListener('online', onOnline); document.removeEventListener('visibilitychange', onVisible); document.removeEventListener('visibilitychange', onHide); flush(); saveCache(); void dropWake(`turn:${id}`); ws?.close(); };
  });
  /** the onMount's own "connect now": a bot's conversation whose workspace has just come up connects at once */
  let reconnect: (() => void) | null = null;
  let wasDown = false;
  $effect(() => { const down = wsDown && !wsRunning; untrack(() => { const was = wasDown; wasDown = down; if (was && !down) reconnect?.(); }); });
  let changeT: ReturnType<typeof setTimeout> | undefined;
  let refreshT: ReturnType<typeof setTimeout> | undefined;
  function refreshSoon() { clearTimeout(refreshT); refreshT = setTimeout(() => { refresh(); loadScheduled(); }, 300); }
  // What holds the conversation changes without an event of its journal: the owner's "Pause" put or lifted — the adapter says so in the common
  // chat alone, every other conversation and worker of the bot hears nothing —, the wait of the settings over after the adapter's start,
  // another conversation's mark of the limit and its time. The record in the hub's snapshot (the tree) has it at once: the record of the
  // composer is read again when the snapshot's words of the hold change — not when they differ from the composer's (a snapshot behind the read
  // would read it again and again), and not when the read has them already (the note of the pause read it first). No timer, no poll (…and the
  // bot's new sign-in it waits for: a worker or a conversation other than the common chat hears nothing else of it) (…and, a worker's going on
  // called off or set again and the midnight its day budget puts it off until — `continues`, `wait_until` of its record: a message into its
  // queue takes `continues: false` off, and its conversation hears nothing of it; the time of a wake of a wait is not in the key — as before:
  // its change reads nothing again)
  const heldKey = (s: SessionInfo | null | undefined): string | null => { if (!s) return null; const n = accountNextOf(s); return `${s.waits_for ?? ''}|${s.limit_until ?? ''}|${n ? `${n.why}:${n.account ?? ''}` : ''}|${s.continues === false ? 'off' : ''}|${s.waits_for === 'day_budget' ? s.wait_until ?? '' : ''}|${s.engine_next || s.engine_left ? JSON.stringify([engineNextOf(s), engineLeftOf(s)]) : ''}`; };
  let heldSeen: string | null = null;
  $effect(() => {
    const k = heldKey(data.infoOf({ project, kind: 'session', id }) as SessionInfo | null);
    // (a snapshot without the conversation — a moment of the tree — is no change: the next one is compared with the last that had it)
    untrack(() => { if (k == null) return; const was = heldSeen; heldSeen = k; if (was != null && k !== was && k !== heldKey(info)) refreshSoon(); });
  });
  async function refresh() {
    try {
      const r = await api.sessionGet(project, id); info = r.info; if (r.caps) caps = r.caps; clearTimeout(changeT); changeT = setTimeout(() => onchange?.(), 700);
      // the journal got shorter (an edit from another tab or before connecting) — re-read the whole
      // feed
      if ((r.info.last_seq ?? 0) < lastSeq) { void delChat(project, id); const from = Math.max(0, (r.info.last_seq ?? 0) - PAGE); const list = await api.sessionEvents(project, id, from, undefined, true); evTurn = 0; heldFresh = 0; heldSpeech = []; followFeed(list, 0); events = list; lastSeq = list.length ? list[list.length - 1].seq : 0; olderCount = from; importV = jver(r.info); await tick(); scroll(); scheduleSave(); void fillRows(); }
    } catch {}
  }
  /** Exact context for Claude — control `get_context_usage` (summary: no API calls); called after a turn, at most once per 1.5 s. */
  function scheduleCtx() { clearTimeout(ctxTimer); ctxTimer = setTimeout(fetchCtx, 1500); }
  // a long turn with dozens of tool calls: the context chip also refreshes as it goes, every 20
  // s
  $effect(() => { if (!working) return; const i = setInterval(fetchCtx, 20000); return () => clearInterval(i); });
  async function fetchCtx() {
    if (adapter.id !== 'claude' || !info?.alive) return; const era = eraSeq;
    try {
      const r = await api.sessionControl(project, id, { subtype: 'get_context_usage', detail: 'summary' }); const c = r?.response ?? r;
      if (c?.maxTokens) ctxProvider = { used: c.totalTokens ?? 0, window: c.maxTokens, pct: c.percentage ?? Math.round(((c.totalTokens ?? 0) / c.maxTokens) * 100), source: 'provider', threshold: c.autoCompactThreshold ?? undefined, categories: (c.categories ?? []).filter((x: any) => x.kind === 'used').map((x: any) => ({ name: x.name, tokens: x.tokens })), era, agent: 'claude' };
    } catch {}
  }
  async function scroll() { await tick(); if (log && stick && !positioningLog) log.scrollTop = log.scrollHeight; }

  const status = $derived(info?.status ?? 'connecting');
  const working = $derived(status === 'working' || status === 'starting');

  // ---------- work beside the conversation ---------- The subagents, the commands left in the background and the engine's
  // other background tasks are read once from the feed's events (subagents.ts) — for the group lines of the feed, a
  // subagent's own feed and the shelf over the composer alike.
  const work = $derived(readWork(events, { alive: !!info?.alive, working: working || status === 'waiting', tasks: info ? info.tasks ?? null : null, tasksSeq: info?.last_seq ?? 0 }, (n, i) => `${adapter.toolLabel(n)} ${summary(n, i)}`.trim()));
  const shelf = $derived(shelfOf(work));
  /** something works beside the conversation: its clocks tick by the second (the feed's own `now` ticks by ten) */
  const workLive = $derived(shelf.length > 0 || [...work.subs.values()].some(s => s.state === 'working') || [...work.bgs.values()].some(b => b.state === 'working'));
  let secNow = $state(Date.now());
  $effect(() => { if (!workLive) return; secNow = Date.now(); const h = setInterval(() => (secNow = Date.now()), 1000); return () => clearInterval(h); });
  // …and the conversation's record is read again now and then: its list of running tasks is what says that a task the feed still shows
  // at work is gone without a word of its end (the feed's events alone never say it)
  $effect(() => { if (!workLive) return; const h = setInterval(() => void refresh(), 20000); return () => clearInterval(h); });
  /** what the adapter takes (the conversation's caps): the end of a file, a message handed into a running turn, a queue that waits
   *  after a stop. An adapter from before says none of them, and the app shows what it showed */
  const canTail = $derived(caps?.fs_tail === true);
  const queuePaused = $derived(info?.queue_paused === true && queued.length > 0);
  const engSays = $derived.by(() => { const n = engNext; const q = queued.length > 0; if (!n) return ''; const engine = engineTitle(n.agent); return n.waits ? t('eng.first.' + n.waits, { cur: adapter.name, engine, n: n.tasks }) : `${t(q ? 'eng.nextQueued' : 'eng.next', { engine })} ${t(n.back ? 'eng.ownWill' : 'eng.recapWill')}`; });
  // (`turn` of a chat at rest: its engine may go on by itself some seconds after a turn — the adapter tells nobody when they are over, so the record is read again)
  $effect(() => { if (engNext?.waits !== 'turn' || status !== 'idle') return; const h = setTimeout(() => void refresh(), 6000); return () => clearTimeout(h); });
  /** the chat has just gone over and its new engine is being started: until its process is there the record says "exited", as it does of one that did not start —
   *  that one the feed has a word of. Nothing is offered meanwhile, nor is the chat called stopped: some seconds at the most */
  const engComing = $derived.by(() => { const m = moves.at(-1), t = now; return !!m && (status === 'exited' || status === 'error') && Math.abs(t - m.ts) < 15_000 && !eraEvents.some(e => ['exit', 'error', 'result', 'interrupt'].includes(e.kind) || (e.kind === 'system' && e.subtype === 'agent_note')); });
  /** the new engine has not answered yet and nothing runs: the one of before is still there for the asking, for as long as the record has it (`engine_left` goes
   *  with the first turn answered) — a turn that failed or that the owner stopped is no answer */
  const engLeft = $derived.by(() => { const l = engineLeftOf(info); return l && !engNext && !engComing && !working && status !== 'waiting' && !eraEvents.some(e => e.kind === 'result' && e.num_turns !== 0 && !e.is_error && !e.stopped) ? l : null; });
  /** the main chat of a bot whose new engine has not come to it, or was refused by it: the service's word (`message` is the chat's own record's) — not once the
   *  chat is there: the word of the bot's record may be half a minute late */
  const engBot = $derived.by(() => { const b = mainOf; const x = b && !engNext ? engineSwitchOf(b.engine_switch) : null; return x && x.chat === id && x.to !== info?.agent && switchOpen(x) ? x : null; });
  $effect(() => { if (engBot || (mainOf && pickerOpen)) void botEngine.load().catch(() => {}); });
  const canSteer = $derived(!engNext && caps?.steer === true && !info?.bot && (working || status === 'waiting') && !queuePaused);
  // (while a change of the engine waits its line says where the queue goes)
  const queueLimit = $derived(engNext ? null : queueUntil(info));
  const queueHead = $derived(!info?.bot && caps?.queue_pause === true && queued.length > 0 && (queuePaused || !engNext) && (queuePaused || !!queueLimit || working || status === 'waiting'));
  const queueN = $derived(info?.queued_total ?? queued.length);
  /** stops asked for whose outcome the feed has not said yet: by the task's id and by its call's */
  let stopping = $state<Record<string, boolean>>({});
  async function stopWork(taskId: string | null, call: string, name: string) {
    if (!taskId || stopping[taskId]) return;
    stopping[taskId] = true; stopping[call] = true;
    const ok = await stopTask(taskId);
    if (ok) toast(t('sa.stoppedToast', { name }), 'info');
    // how it ended the engine says in the feed; the mark is taken off after a while if it never does
    setTimeout(() => { delete stopping[taskId]; delete stopping[call]; }, ok ? 15000 : 0);
  }
  const stopSub = (s: Sub) => void stopWork(s.taskId, s.id, s.name || t('sa.unnamed'));
  const stopBg = (b: Bg) => void stopWork(b.taskId, b.id, b.command);
  const shelfStop = (it: ShelfItem) => void stopWork(it.taskId, it.sub?.id ?? it.bg?.id ?? it.key, it.name || t('sa.unnamed'));
  async function stopAllWork() {
    const live = shelf.filter(i => i.state === 'working' && i.canStop && !!i.taskId);
    await Promise.all(live.map((i) => { const tid = i.taskId as string, call = i.sub?.id ?? i.bg?.id ?? i.key; stopping[tid] = true; stopping[call] = true; setTimeout(() => { delete stopping[tid]; delete stopping[call]; }, 15000); return stopTask(tid); }));
    toast(t('shelf.stoppedAll'), 'info');
  }
  /** The subagent whose own feed is open: beside the conversation while it is wide enough, over it otherwise — then a view with an
   *  address of its own (`#agent=<conversation>:<call>`), so the system's Back returns to the conversation, to the place it was left
   *  at. From one subagent to the next the address is replaced: Back does not walk through all of them. */
  let agentOpen = $state<string | null>(null);
  /** the width a conversation needs to keep a subagent's feed beside itself */
  const AGENT_ROOM = 880;
  const agentDocked = $derived(chatW >= AGENT_ROOM && !sideLower && !lowerHalf);
  const agentHash = (call: string) => `#agent=${encodeURIComponent(id)}:${encodeURIComponent(call)}`;
  const agentState = (call: string) => ({ ...((history.state as Record<string, unknown> | null) ?? {}), agent: `${id}:${call}` });
  const agentMine = () => { const a = (history.state as { agent?: unknown } | null)?.agent; return typeof a === 'string' && a.startsWith(`${id}:`); };
  /** the inspector was open and gave its place to the subagent's feed: it comes back when the feed is closed */
  let gaveInspector = false;
  function showAgent(call: string | null) {
    if (call === null) { closeAgent(); return; }
    if (agentOpen === null && !agentDocked) {
      // beside the conversation the feed stands where the inspector stood (with both open a wide screen has no room for the
      // conversation) — when that gives it the room; otherwise it is a view of its own, and has its address at once: a Back pressed
      // right after it opened returns to the conversation
      const insp = ui.inspector && !ui.isNarrow && !sideLower && !lowerHalf && !chatEl?.closest('.card') ? (document.querySelector('aside.inspector') as HTMLElement | null) : null;
      if (insp && chatW + insp.getBoundingClientRect().width >= AGENT_ROOM) { ui.inspector = false; gaveInspector = true; }
      else if (!agentMine()) { agentOpen = call; history.pushState(agentState(call), '', agentHash(call)); return; }
    }
    agentOpen = call;
    if (agentMine()) history.replaceState(agentState(call), '', agentHash(call));
  }
  function closeAgent() { if (agentMine()) history.back(); else agentOpen = null; }
  $effect(() => { if (agentOpen !== null) return; untrack(() => { if (gaveInspector) { gaveInspector = false; ui.inspector = true; } }); });
  // (a feed that stood beside the conversation and no longer has the room — the window was made narrower — gets its address too, once
  // the width has settled)
  $effect(() => { const docked = agentDocked, call = agentOpen; if (call === null || docked) return; const h = setTimeout(() => { if (!agentMine()) history.pushState(agentState(call), '', agentHash(call)); }, 250); return () => clearTimeout(h); });
  onMount(() => {
    const pop = () => {
      if (!agentMine()) { agentOpen = null; return; }
      const call = String((history.state as { agent: string }).agent).slice(id.length + 1);
      agentOpen = work.subs.has(call) ? call : null;
    };
    window.addEventListener('popstate', pop);
    return () => {
      window.removeEventListener('popstate', pop);
      // the conversation is left with its subagent's view open: the address goes with it
      if (agentMine()) { const { agent: _gone, ...rest } = history.state as Record<string, unknown>; history.replaceState(rest, '', location.pathname + location.search); }
    };
  });
  // the page was loaded at a subagent's address: its feed opens once the conversation's events are here
  let agentRestored = false;
  $effect(() => {
    if (agentRestored || !events.length) return; agentRestored = true;
    untrack(() => {
      const m = location.hash.match(/^#agent=([^:]+):(.+)$/); if (!m) return;
      let conv = '', call = ''; try { conv = decodeURIComponent(m[1]); call = decodeURIComponent(m[2]); } catch { return; }
      if (conv !== id) return;
      // (a tab opened at the address has nothing before it: the conversation gets an entry of its own first, so that closing the
      // feed — which is Back — has where to return to; a page loaded anew at it keeps the entries it had)
      if (work.subs.has(call)) { agentOpen = call; if (!agentMine()) { history.replaceState(history.state, '', location.pathname + location.search); history.pushState(agentState(call), '', agentHash(call)); } }
      else history.replaceState(history.state, '', location.pathname + location.search);
    });
  });
  // a subagent's row of the tree (Work.svelte) opens the conversation and that subagent's feed
  $effect(() => { const f = ui.openAgent; if (!f || f.id !== id) return; const call = f.call; const h = setTimeout(() => { ui.openAgent = null; showAgent(call); }, 250); return () => clearTimeout(h); });
  async function flashRow(selector: string) {
    showAll = true; await tick();
    const el = log?.querySelector(selector) as HTMLElement | null; if (!el) return;
    stick = false; el.scrollIntoView({ block: 'center' }); el.classList.add('flash138'); setTimeout(() => el.classList.remove('flash138'), 1600);
  }
  /** "To its place in the conversation": the row of the subagent in the conversation's feed — of the one the main agent started, for
  a subagent's own */
  async function agentWhere(call: string) {
    let s = work.subs.get(call); while (s?.parent) s = work.subs.get(s.parent);
    if (!s) return;
    opened[`g:${work.lead.get(s.id) ?? s.id}`] = true;
    if (!agentDocked) { closeAgent(); await new Promise((r) => setTimeout(r, 80)); }
    await flashRow(`[data-sub="${CSS.escape(s.id)}"]`);
  }
  function shelfOpen(it: ShelfItem) { if (it.sub) showAgent(it.sub.id); else if (it.bg) { opened[`bg:${it.bg.id}`] = true; void flashRow(`[data-bg="${CSS.escape(it.bg.id)}"]`); } }
  // the queue: a message handed into the running turn, a queue that waits after the owner's stop
  let steering = $state<string | null>(null);
  /** the adapter's refusal as the core passes it on ("agentd: 409 — …"), in its own words */
  const refusal = (e: unknown) => msg(e).replace(/^agentd: \d{3} — /, '');
  async function steerNow(q: { id: string }) { if (steering) return; steering = q.id; try { await api.sessionQueueNow(project, id, q.id); await refresh(); } catch (e) { draftState.error = refusal(e); await refresh().catch(() => {}); } finally { steering = null; } }
  async function resumeQueue() { try { await api.sessionQueueResume(project, id); await refresh(); } catch (e) { draftState.error = refusal(e); } }
  async function clearQueue() { try { await api.sessionQueueClear(project, id); await refresh(); } catch (e) { draftState.error = refusal(e); } }
  /** the owner's messages handed into a running turn that the engine has not taken yet: said under the message until it has (the
   *  engine says so — `steer_read`), or until the turn is over */
  const steerUnread = $derived.by(() => {
    const read = new Set<string>(); const sent: { seq: number; uuid: string }[] = []; let over = 0;
    for (const e of events) {
      if (e.kind === 'steer_read' && typeof e.uuid === 'string') read.add(e.uuid);
      else if (e.kind === 'user' && e.steer === true && !e.parent_tool_use_id) sent.push({ seq: e.seq, uuid: String(e.uuid ?? '') });
      else if ((e.kind === 'result' || e.kind === 'exit') && !e.parent_tool_use_id) over = e.seq;
    }
    return new Set(sent.filter(x => !read.has(x.uuid) && x.seq > over).map(x => x.seq));
  });
  // the screen does not go dark while a turn is running in the open conversation
  $effect(() => { if (working) holdWake(`turn:${id}`); else void dropWake(`turn:${id}`); });
  // "Share" an answer — only where Web Share exists (phones, Safari)
  const canShare = typeof navigator !== 'undefined' && typeof navigator.share === 'function';
  async function shareText(md: string) { try { await navigator.share({ text: plainText(md) }); } catch (e) { if (!/Abort/i.test(String(e))) toast(msg(e), 'bad'); } }
  // share_target: what was shared from the phone — into this conversation's draft as soon as it is
  // open in Thread
  $effect(() => {
    // (…that has a field; and of files — once it is known whether the service lays them in the workspace)
    const sh = data.pendingShare; if (!sh || readOnly || draftState.waits || (sh.files.length && !data.health)) return;
    untrack(() => {
      data.pendingShare = null; const rest: Given[] = [];
      if (sh.text) insertText(sh.text);
      for (const f of sh.files) {
        if (anyFile && !(f.type.startsWith('image/') && takesImages) && !f.type.startsWith('text/')) rest.push({ f: bytesOf(f), folder: false });
        else if (f.type.startsWith('image/')) { if (takesImages) draftState.images.push({ name: f.name, type: f.type, data: f.data, url: `data:${f.type};base64,${f.data}` }); else toast(noImagesWords(), 'info'); }
        else { try { const txt = atob(f.data); if (txt.trim()) insertText(`\n${f.name}:\n${txt.slice(0, 20000)}`); } catch {} }
      }
      addGiven(rest);
      toast(t('share.added'), 'info');
    });
  });
  // outbox without a network: this conversation's entries, sent when the connection returns
  let outbox = $state<OutboxItem[]>([]);
  /** "waits for the network: 1 message · not accepted: …" — what waits in the outbox and what the service said of one it did not
   *  take (whole in the title too: on a phone the words are two lines at most, app.css) */
  const outboxSaid = $derived.by(() => { const list = outbox; const bad = list.find(o => o.error);
    // (one a spending limit refused says which limit, as a send does — the outbox keeps the refusal's word)
    const why = bad?.code ? stopWhy({ status: 402, body: { code: bad.code, reason: bad.reason, error: bad.error } }) : null;
    return t('outbox.waiting', { n: list.length }) + (bad ? ` · ${t('outbox.failed', { err: why ?? bad.error ?? '' })}` : ''); });
  async function loadOutbox() { outbox = (await listOutbox()).filter(o => o.project === project && o.session === id); }
  async function dropOutbox(oid: string) { await delOutbox(oid); await loadOutbox(); }
  // (a bot's conversation sends through the host's inbox: its outbox goes as soon as the service is reached — the hub is —, the workspace
  // running or not)
  $effect(() => { if (conn === 'live' || (!!inboxBot && data.hubLive)) untrack(() => { loadOutbox().then(() => { if (outbox.some(o => !o.error)) flushOutbox(() => toast(t('outbox.sent', { n: 1 }), 'info')).then(() => loadOutbox()); }); }); });
  $effect(() => { const h = () => { void loadOutbox(); }; window.addEventListener('agents:outbox', h); return () => window.removeEventListener('agents:outbox', h); });
  /** The requests that are over: answered; left behind by a turn the owner stopped, by a process that has gone, by an engine the chat has gone from — nothing is there to
   *  take the answer */
  const askedUpTo = $derived.by(() => { for (let i = events.length - 1; i >= 0; i--) if (events[i].kind === 'interrupt' || events[i].kind === 'exit') return Math.max(eraSeq, events[i].seq); return eraSeq; });
  const pendingIds = $derived(new Set([...events.filter(e => e.kind === 'permission_result' || (e.kind === 'permission_request' && e.seq < askedUpTo)).map(e => e.request_id), ...Object.keys(draftState.permissionSent).filter(id => draftState.permissionSent[id])]));
  const pendingRequest = $derived(status === 'waiting' ? [...events].reverse().find(e => e.kind === 'permission_request' && !pendingIds.has(e.request_id)) : undefined);
  /** the requests that wait for the owner, under the fold of a tabletop (`lowerHalf`): out of the feed, at the top of the composer */
  const lowerAsks = $derived(lowerHalf && !readOnly && status === 'waiting' ? events.filter(e => e.kind === 'permission_request' && !pendingIds.has(e.request_id)) : []);
  const lowerIds = $derived(new Set(lowerAsks.map(e => e.request_id)));
  // a conversation that waits for a slot takes a new message into the same queue, behind what waits already: sent as a
  // prompt it would be queued all the same, and could overtake the older ones if a slot came free at that moment
  const queueing = $derived(!draftState.editing && (working || status === 'waiting' || waitsSlot));
  // A bot's conversation asleep: its process was stopped at rest, and the owner's message starts it by itself — it is free,
  // as in the bot's list; the message goes as it is, with nothing said of resuming
  const sleeping = $derived(asleep(info));
  const resuming = $derived(!draftState.editing && !queueing && !sleeping && !engNext && !engComing && (status === 'exited' || status === 'error' || info?.alive === false));
  /** (a bot's conversation whose socket is not there: the message goes to the host's inbox whatever the conversation is doing, and what
   *  the app last heard of its turn is old — the press is on and says "Send", as Enter does) */
  const queueLook = $derived(queueing && !(inboxBot && conn !== 'live'));
  // "Conversation": in place of "Send" while there is nothing to send and the agent is at rest; in the options always — where the chat has no
  // conversation by voice (not on a subscription) it says why. `off` — the owner has not allowed them yet: the first press asks
  // (TalkConsent.svelte) (`live` — a bot's chat, or one that goes by the gate: the gate's voice — it asks the owner apart, and speaks under the
  // bot's name)
  const talkWay = $derived.by(() => { const w = caps?.voice_call; return w === 'yes' || w === 'off' || w === 'route' || w === 'live' ? w : null; });
  const talkBot = $derived(info?.bot?.kind === 'chat' ? data.bot(info.bot.id) : undefined);
  const talkVoice = $derived<Voice>(talkWay !== 'live' ? { kind: info?.agent ?? 'claude' } : { kind: 'live', live: true, bot: !!info?.bot, name: info?.bot ? talkBot?.name || info?.label || info?.title || undefined : undefined, works: worksOn() });
  /** What the chat works on, when its maker is not the one its talk goes to: by the model where that says it, else by the engine. */
  function worksOn(): string | undefined {
    const m = (info?.model ?? '').toLowerCase(); if (/^(gpt|o\d|codex)/.test(m.replace(/^.*\//, ''))) return undefined;
    const of = m ? [['claude', 'Claude'], ['gemini', 'Gemini'], ['deepseek', 'DeepSeek'], ['grok', 'Grok'], ['kimi', 'Kimi'], ['qwen', 'Qwen'], ['glm', 'GLM']].find(([k]) => m.includes(k))?.[1] : undefined;
    return of ?? (info?.agent === 'codex' || (m && info?.agent !== 'claude') ? undefined : info?.agent === 'claude' ? 'Claude' : engineTitle(info?.agent ?? '') || undefined);
  }
  /** What the agent is at this moment, in a few words: the last call of a tool of the turn that runs. */
  const talkDoing = $derived.by(() => {
    if (!talkHere || !talk.atWork) return '';
    for (let i = events.length - 1, n = 0; i >= 0 && n < 80; i--, n++) {
      const e = events[i]; if (e.kind === 'result' || e.kind === 'user') return '';
      const c = e.kind === 'assistant' && !e.parent_tool_use_id && Array.isArray(e.content) ? e.content.findLast((b: any) => b?.type === 'tool_use') : null;
      if (c) return (summary(c.name, c.input) || c.name).replace(/\s+/g, ' ').trim().slice(0, 80);
    }
    return '';
  });
  const talkBtn = $derived(!!talkWay && talkWay !== 'route' && !talkHere && !queueing && !voice.dictates && !draftState.editing && !draftState.sending && !draftState.readingImages && !draftState.text.trim() && !draftState.images.length && !draftState.files.length);
  const talkPress = (e?: MouseEvent) => { talk.byKey = !!(e?.currentTarget as HTMLElement | null)?.matches?.(':focus-visible') && !e?.detail; if (talkWay === 'route') talk.note = { ws: project, session: id, text: t('talk.err.route', voiceOf(info?.agent)), bad: false }; else void talk.press(project, id, talkVoice); };
  const noDraft = $derived(!draftState.text.trim() && !draftState.images.length && !draftState.files.length), noFit = $derived(files.unfit(draftState));
  const sendLabel = $derived(draftState.sending || draftState.waits ? t('cmp.sending') : draftState.editing ? t('cmp.saveEdit') : queueLook ? t('cmp.queueAction') : resuming ? t('cmp.resumeSend') : t('agents.send'));
  /** a wait of the bot will wake this conversation: it says so as the bot's list does — "waiting ↻ until 15:40" */
  const wakeWaits = $derived(waitsWake(info));
  const connectionLabel = $derived(conn !== 'live' ? (wsDown ? downLabel : connectedOnce || conn === 'lost' ? t('agents.reconnecting') : t('agents.connecting')) : draftState.sending ? t('cmp.sending') : working ? t('cmp.typing') : status === 'waiting' ? t('agents.waiting') : waitsSlot ? t('bots.th.st.waiting_slot') : heldLabel ? heldLabel : waitsBudget ? t('bots.th.st.waiting_budget') : wakeWaits ? threadWord('waiting_wake', info) ?? '' : sleeping ? t('bots.th.st.idle') : status === 'exited' ? t('st.exited') : status === 'error' ? t('st.failed') : cutOff(info) ? t('turn.failed') : t('agents.idle'));
  async function jumpDecision() {
    if (!pendingRequest) { ui.section = 'inbox'; return; }
    positioningLog = true; stick = false; showAll = true;
    try {
      await tick(); await new Promise<void>(resolve => requestAnimationFrame(() => resolve()));
      const el = log?.querySelector(`[data-request="${CSS.escape(pendingRequest.request_id)}"]`) as HTMLElement | null;
      if (el && log) {
        log.scrollTop += el.getBoundingClientRect().top - log.getBoundingClientRect().top - Math.max(0, (log.clientHeight - el.clientHeight) / 2);
        // (the action, not the "⧉" of a block of code of the plan over it)
        (el.querySelector('button:not(:disabled, [data-plan] *), input') as HTMLElement | null)?.focus({ preventScroll: true });
      }
      await new Promise<void>(resolve => requestAnimationFrame(() => resolve()));
    } finally { positioningLog = false; stick = false; }
  }
  /** A choice of engine on its way to the core. It goes when the window of the models closes — and a press of "Send" closes that window: the message waits for
   *  it, or it would go to the engine of before. Refused — the message stays in the field, the words say why */
  let engGoing: Promise<void> | null = null; let engFailed = false;
  function engineGoes(f: () => Promise<void>): Promise<void> { engFailed = false; const g = f().finally(() => { if (engGoing === g) engGoing = null; }); engGoing = g; return g; }
  /** a command of the engine the chat is leaving is no message for the one that gets the next: said so (`true`), for one sent now and one put off */
  function oldCommand(body: string): boolean {
    const name = engNext ? /^\/([\w-]+)/.exec(body)?.[1] : null; if (!name || !engNext || !adapter.commands(caps).some(c => c.name === name)) return false;
    draftState.error = t('eng.cmd', { cmd: '/' + name, cur: adapter.name, engine: engineTitle(engNext.agent) }); return true;
  }
  /** `false` — nothing went: the change of the engine is asked about, on its way or refused, or it was a command of the engine of before */
  async function send(): Promise<boolean | void> {
    if (ui.engineAsk) return false;   // (the question about the bot's engine is open: the press that closed the window of the models is no answer to it)
    if (engGoing) { if (draftState.sending) return false; draftState.sending = true; try { await engGoing; } finally { draftState.sending = false; } if (engFailed) return false; }
    // (one with files goes when they are there, by itself)
    if (draftState.waits) { if (draftState.next.trim()) held(); return false; } if (draftState.files.length) { if (!draftState.sending && !draftState.readingImages) { popup = null; files.press(DRAFT, skillsGo()); } return; }
    const draft = draftState.text, attachments = [...draftState.images], edit = draftState.editing, enqueue = queueing;
    const body = draft.trim(); if (draftState.sending || draftState.readingImages || (!body && !attachments.length)) return;
    if (!attachments.length && !edit && oldCommand(body)) return false;
    // (a draft may come with pictures from a conversation of another engine: the owner takes them off, nothing is dropped unasked)
    if (attachments.length && !takesImages) { draftState.error = t('cmp.noImagesDraft', { name: (nextAdapter ?? adapter).name }); return; }
    const sig = draftSig(draft, attachments); const label = oneLine(body, 60) || `[${attachments.length} img]`;
    // a conversation of a bot goes through the host's inbox: the service takes it whatever the workspace is doing, so only the
    // device's own network decides whether it waits in the outbox — and there under a request_id of its own (outbox.ts)
    const ib = !edit ? inboxBot : null;
    // no connection — into the outbox: goes out by itself when the network returns; a history edit and the queue
    // wait for a live socket. The socket may still count as alive in the first seconds after the network vanishes
    // — look at navigator.onLine too
    const netDown = typeof navigator !== 'undefined' && navigator.onLine === false;
    const offline = ib ? netDown : conn !== 'live' || netDown;
    // (a second press while the first is being put there — a double click, Enter twice — puts nothing more: `sending`; and a message of
    // a bot's conversation waits there under the draft's request_id — one whose answer did not come before the network went is the same
    // record once it is back)
    const toOutbox = async () => {
      draftState.sending = true;
      try {
        const content: unknown[] = attachments.map(im => ({ type: 'image', source: { type: 'base64', media_type: im.type, data: im.data } }));
        if (body) content.push({ type: 'text', text: body });
        await enqueueOutbox(project, id, content, body || `[${attachments.length} img]`, ib ? { bot: ib.id, chat: id, request_id: ridOf(sig).rid } : undefined);
        if (draftState.text === draft) draftState.text = ''; draftState.images = draftState.images.filter(im => !attachments.includes(im));
        await loadOutbox(); toast(t('outbox.queued'), 'info'); tick().then(autoGrow);
      } finally { draftState.sending = false; }
    };
    if (offline) { if (edit || (enqueue && !ib)) return; await toOutbox(); return; }
    draftState.sending = true; popup = null; draftState.error = '';
    try {
      const m = !attachments.length ? body.match(/^\/([\w-]+)\s*([\s\S]*)$/) : null;
      if (m && await runCommand(m[1], m[2].trim())) { if (!draftState.error && draftState.text === draft) draftState.text = ''; tick().then(autoGrow); return; }
      const content: unknown[] = attachments.map(im => ({ type: 'image', source: { type: 'base64', media_type: im.type, data: im.data } }));
      const to = engNext?.agent ?? info?.agent ?? 'claude', at = engNext?.at ?? 0, read = skillsRead;
      const pendingSkills = edit ? [] : skillSel.filter(n => !read.includes(n));
      if (pendingSkills.length && !skillsAll.length) skillsAll = (await agents.skills()).skills;
      const block = pendingSkills.length ? skillsBlock(pendingSkills, skillsAll) : '';
      const bodyText = block && body ? `${block}\n---\n${body}` : body;
      if (bodyText) content.push({ type: 'text', text: bodyText });
      let via: 'sent' | 'repeat' | 'kept' | 'before' = 'before';
      if (edit) await api.sessionEdit(project, id, { seq: edit.seq, content });
      // a bot's conversation: the host's inbox — into its queue when the conversation is busy, its process started when it has none (the
      // adapter does both); not recorded — the draft stays with the words why
      else if (ib && (via = await sendInbox(ib, content, sig, label)) !== 'before') { if (via === 'kept') return; }
      // The queue accepts both text and images; permissions are not bypassed by a new
      // message.
      else if (enqueue) await api.sessionQueue(project, id, content);
      else {
        // (a conversation asleep is not resumed: the message itself wakes it — the adapter answers `{queued}` and starts it)
        // (nor is one that goes to another engine with this message: that would bring back the engine it leaves — whatever engine it is, by the record)
        if (!sleeping && !info?.engine_next && (status === 'exited' || status === 'error' || info?.alive === false)) {
        await api.sessionCreate(project, { resume: id });
        for (let i = 0; i < 20; i++) { await refresh(); if (info?.alive) break; await new Promise(r => setTimeout(r, 500)); }
        }
        const r = await api.sessionPrompt(project, id, content) as unknown as { waits_for?: unknown } | undefined;
        // (under the core's spending stop the owner's word does not overtake a continuation after a limit that waits in the queue — the
        // adapter answers `{queued, waits_for: "host_limit"}`: it waits behind it)
        if (r?.waits_for === 'host_limit') inboxSaid = { text: t('hl.said.behind'), bad: false };
      }
      // Clear only the confirmed send, not new text typed during the request.
      if (draftState.text === draft) draftState.text = '';
      draftState.images = draftState.images.filter(im => !attachments.includes(im));
      if (edit && draftState.editing === edit) { draftState.editing = null; if (!draftState.text) draftState.text = draftState.beforeEdit?.text ?? ''; draftState.images = [...(draftState.beforeEdit?.images ?? []), ...draftState.images]; draftState.files = [...(draftState.beforeEdit?.files ?? []), ...draftState.files]; draftState.beforeEdit = null; }
      // (a record a request before this one made carried what was attached then: the skills of this one are not known to be in it — they
      // stay to go with the next message)
      if (block && via !== 'repeat') { skillSent = [...new Set([...read, ...pendingSkills])]; skillSentTo = to; skillSentAt = at; skillsPersist(); }
      tick().then(autoGrow); await refresh();
    } catch (e) {
      // the network vanished mid-send — not an error but the outbox (if it is a regular
      // message)
      if (e instanceof OfflineError && !edit && !enqueue) { draftState.sending = false; await toOutbox(); return; }
      // the request hung: the core may have accepted it — do not resend, ask to look at the feed instead (the draft
      // stays)
      if (e instanceof TimeoutError) { draftState.error = t('cmp.sendUnconfirmed'); return; }
      // (the core's spending limit takes no message, no queued one and no edit — 402 in its words; not a failure of the send: the draft, and
      // the edit, stay)
      const spent = spendRefusal(e, edit ? 'hl.r.edit' : 'hl.r.message');
      // (a refusal of a chat that changes or has changed its engine is the adapter's sentence for the owner: without the prefix of the core)
      draftState.error = spent ?? `${t('cmp.sendFailed')} ${engNext || eraSeq ? refusal(e) : msg(e)}`;
    }
    finally { draftState.sending = false; }
  }
  /** Images as attachments: from the 📎 button, from the clipboard (Ctrl+V / ⌘V) and by drag-and-drop; non-images are
   *  skipped with a hint */
  function addImages(list: Iterable<File>) {
    if (!takesImages) { toast(noImagesWords(), 'info'); return; }
    let skipped = 0;
    for (const f of list) {
      if (!f.type.startsWith('image/')) { skipped++; continue; }
      const r = new FileReader();
      draftState.readingImages++;
      r.onload = () => { const url = String(r.result); draftState.images.push({ name: f.name || `pasted-${Date.now()}.png`, type: f.type || 'image/png', data: url.split(',')[1] ?? '', url }); };
      r.onerror = () => { draftState.error = t('cmp.attachmentFailed', { name: f.name }); };
      r.onloadend = () => { draftState.readingImages--; };
      try { r.readAsDataURL(f); } catch { draftState.readingImages--; draftState.error = t('cmp.attachmentFailed', { name: f.name }); }
    }
    if (skipped) toast(t('cmp.imagesOnly'), 'info');
  }
  /** what the app has as base64, as a file */
  const bytesOf = (f: { name: string; type: string; data: string }): File => { const bin = atob(f.data), arr = new Uint8Array(bin.length); for (let i = 0; i < bin.length; i++) arr[i] = bin.charCodeAt(i); return new File([arr], f.name, { type: f.type }); };
  /** …where the chat takes files: a picture the engine takes goes in the message itself, as ever; everything else is a file. The four kinds of a picture are all that any engine takes */
  function addGiven(l: Given[]) {
    if (!l.length || held()) return; if (!anyFile) { addImages(l.map(x => x.f)); return; }
    const seen = l.filter(x => takesImages && !x.folder && /^image\/(png|jpeg|gif|webp)$/.test(x.f.type)), rest = l.filter(x => !seen.includes(x));
    if (seen.length) addImages(seen.map(x => x.f)); if (rest.length) void files.attach(DRAFT, rest);
  }
  function attach(e: Event) { const l = Array.from((e.target as HTMLInputElement).files ?? []); addGiven(l.map(f => ({ f, folder: false }))); (e.target as HTMLInputElement).value = ''; }
  function onPaste(e: ClipboardEvent) {
    const l = givenBy(e.clipboardData);
    if (!l.length) return;
    e.preventDefault(); addGiven(l);
  }
  function onDrop(e: DragEvent) { e.preventDefault(); dragging = false; addGiven(givenBy(e.dataTransfer)); }
  let dragging = $state(false);
  /** …let go anywhere over the chat, as over a room: beside the field the browser would open the file in place of the app */
  function dropOver(el: HTMLElement) {
    const on = (e: DragEvent) => anyFile && !readOnly && !retired && !!e.dataTransfer?.types.includes('Files');
    const over = (e: DragEvent) => { if (on(e)) { e.preventDefault(); dragging = true; } }, leave = (e: DragEvent) => { if (!el.contains(e.relatedTarget as Node | null)) dragging = false; }, drop = (e: DragEvent) => { if (on(e) && !e.defaultPrevented) onDrop(e); };
    el.addEventListener('dragover', over); el.addEventListener('dragleave', leave); el.addEventListener('drop', drop); return { destroy() { el.removeEventListener('dragover', over); el.removeEventListener('dragleave', leave); el.removeEventListener('drop', drop); } };
  }
  async function answer(req: SessionEvent, behavior: 'allow' | 'deny', extra: Record<string, unknown> = {}) {
    const rid = req.request_id; if (draftState.permissionPending[rid] || pendingIds.has(rid)) return;
    draftState.permissionPending[rid] = true; draftState.permissionErrors[rid] = '';
    try { await api.sessionPermission(project, id, { request_id: rid, behavior, ...extra }); draftState.permissionSent[rid] = true; }
    catch (e) { draftState.permissionErrors[rid] = msg(e); }
    finally { draftState.permissionPending[rid] = false; }
  }
  // answers to AskUserQuestion: the chosen options per question (multiSelect — several) or free text
  let picks = $state<Record<string, Record<string, string[]>>>({});
  let custom = $state<Record<string, Record<string, string>>>({});
  function pick(rid: string, q: string, label: string, multi: boolean) {
    const cur = picks[rid]?.[q] ?? [];
    const next = multi ? (cur.includes(label) ? cur.filter(l => l !== label) : [...cur, label]) : [label];
    picks[rid] = { ...(picks[rid] ?? {}), [q]: next };
  }
  const canAnswer = (req: SessionEvent) => (req.input?.questions ?? []).length > 0 && (req.input.questions as any[]).every(q => custom[req.request_id]?.[q.question]?.trim() || picks[req.request_id]?.[q.question]?.length);
  function submitAnswers(req: SessionEvent) {
    if (!canAnswer(req)) { draftState.permissionErrors[req.request_id] = t('ux.answerRequired'); return; }
    const answers: Record<string, string> = {};
    for (const q of req.input?.questions ?? []) {
      const own = custom[req.request_id]?.[q.question]?.trim();
      answers[q.question] = own || (picks[req.request_id]?.[q.question] ?? []).join(', ');
    }
    answer(req, 'allow', { answers });
  }
  async function interrupt() { try { await api.sessionInterrupt(project, id); } catch (e) { draftState.error = msg(e); } }
  async function resume() { try { await api.sessionCreate(project, { resume: id }); await refresh(); } catch (e) { draftState.error = msg(e); } }
  function summary(name: string, input: any): string { return adapter.toolSummary(name, input); }
  function resultText(content: any): string {
    if (typeof content === 'string') return content;
    if (Array.isArray(content)) return content.map((b: any) => (b.type === 'text' ? b.text : b.type === 'tool_result' ? resultText(b.content) : '')).join('\n');
    return content ? JSON.stringify(content) : '';
  }
  const toolResults = $derived.by(() => {
    const m: Record<string, { text: string; error: boolean; truncated: boolean; full: number; seq: number; declined: boolean }> = {};
    for (const e of events) if (e.kind === 'tool_result') for (const b of e.content ?? []) if (b.type === 'tool_result') m[b.tool_use_id] = { text: resultText(b.content), error: !!b.is_error, truncated: !!b.truncated, full: b.full_len ?? 0, seq: e.seq, declined: !!b.declined };
    return m;
  });
  // The files an answer names (Answer.svelte). A relative name is told from the folder of the chat; "Show in 'Files'" opens the tab beside the chat — a bot's place
  // in a room has none, its files are seen in the bot's own chat. The answers of the turn that goes on are looked at again when it is over (`turnFrom` — where it
  // began)
  const toFiles = $derived.by(() => { const b = readOnly ? data.botOf(info) : null, chat = readOnly ? b?.chat_session : id; return chat ? (path: string, dir: boolean) => ui.showFile(project, chat, path, dir, b?.id) : undefined; });
  const placeAt = (dir: () => string): Place => ({ get ws() { return project; }, get dir() { return dir(); }, get covered() { return covered; }, get show() { return toFiles; } });
  const cwd = $derived(info?.cwd || (data.infoOf({ project, kind: 'session', id }) as SessionInfo | null)?.cwd || '');
  const here = placeAt(() => cwd), at = new Map<string, Place>();
  /** a worker has a folder of its own, often a copy: what it said names files from there */
  function placeOf(worker: string | undefined): Place { const dir = workerOf(worker)?.cwd; if (!dir) return here; let p = at.get(dir); if (!p) at.set(dir, p = placeAt(() => dir)); return p; }
  /** the answers that came while the chat is open, and when (this device's clock) */
  const born = new Map<number, number>();
  const turnFrom = $derived.by(() => { if (!working && status !== 'waiting') return Infinity; for (let i = events.length - 1; i >= 0; i--) { const e = events[i]; if (e.kind === 'result' || (e.kind === 'user' && !e.parent_tool_use_id)) return e.seq; } return 0; });
  function fmtTokens(n?: number) { if (n == null) return '—'; if (n >= 1e6) return (n / 1e6).toFixed(1).replace(/\.0$/, '') + 'M'; if (n >= 1000) return (n / 1000).toFixed(n >= 10000 ? 0 : 1).replace(/\.0$/, '') + 'k'; return String(n); }
  // Turn summary. The parts are joined here, not in the markup: Svelte drops the leading whitespace of every `{#if}` block, so a " · " written
  // inside one lost its left half ("12.7 s· 1 turn"). The money is the turn's own (`cost_usd`, which agentd counts as the difference of the
  // totals): Claude Code's `total_cost_usd` is the sum for the whole conversation, and a 12-second turn showed the hundreds of dollars the
  // conversation had cost by then. A journal written before agentd counted the turn cost has no `cost_usd` — then the row shows no money
  // rather than the wrong one. A failed turn is said by `is_error` alone, never by the subtype: Claude Code calls a turn its API refused
  // `success`. One the owner stopped (`stopped`) is no failure.
  function turnParts(e: SessionEvent): string[] {
    const parts = [e.stopped ? t('turn.stopped') : e.is_error ? '⚠️ ' + t('turn.failed') : '✓', `${((e.duration_ms ?? 0) / 1000).toFixed(1)} s`];
    if (e.num_turns) parts.push(tn('agents.turns', e.num_turns));
    const u = e.usage;
    if (u) {
      parts.push(`${fmtTokens(u.input_tokens)}↑ ${fmtTokens(u.output_tokens)}↓`);
      if (u.cache_read_input_tokens || u.cache_creation_input_tokens) {
        parts.push(`${t('cmp.cache')} ${fmtTokens(u.cache_read_input_tokens)}↺`);
        if (u.cache_creation_input_tokens) parts.push(`+${fmtTokens(u.cache_creation_input_tokens)}`);
      }
    }
    if (typeof e.cost_usd === 'number' && e.cost_usd > 0) parts.push('$' + e.cost_usd.toFixed(e.cost_usd < 1 ? 3 : 2));
    return parts;
  }
  /** Where the engine's words are cut: some 300 characters, at a space when one is near, never inside a character of two units */
  function cutAt(s: string): number {
    if (s.length <= 320) return s.length;
    const sp = s.lastIndexOf(' ', 300); if (sp > 240) return sp;
    return /[\uD800-\uDBFF]/.test(s[299]) ? 299 : 300;
  }
  // model, effort and mode — menus in the composer; labels and lists come from the adapter, facts — from agentd caps
  $effect(() => { if (!working) live = ''; });
  // read-aloud as the answer goes: finished sentences of the live text go to the queue; the generation = the seq of the
  // owner's last message; the final flush — from the text of the finished message (the tail of the last chunk does not reach
  // the client: agentd flushes the live buffer right after the finished message)
  let spokenGen = -1; let spokenOffset = 0; let spokenChars = 0;
  const SPEAK_CAP = 2000;
  function speakLive(text: string, gen: number, final = false) {
    if (readOnly) return;   // (what a bot says in its place in a room is not the owner's to hear here)
    if (gen !== spokenGen) { spokenGen = gen; spokenOffset = 0; spokenChars = 0; }
    if (spokenChars >= SPEAK_CAP) return;
    const { chunks, ends, end } = sentencesFrom(text, spokenOffset);
    const tail = final ? text.slice(end).replace(/```[\s\S]*?```/g, ` ${t('own.code')} `).trim() : '';
    const all = tail && /[\p{L}\p{N}]{3,}/u.test(tail) ? [...chunks, tail] : chunks;
    // (known by where it ends: two sentences as long as each other are not one sentence said twice)
    for (const [i, c] of all.entries()) { if (spokenChars >= SPEAK_CAP) break; spokenChars += c.length; voice.enqueue(`${id}:${gen}:${ends[i] ?? text.length}`, c); }
    spokenOffset = final ? text.length : end;
  }
  // turn generation — the seq of the owner's last message: the same for the live text and for the final flush
  const turnGen = $derived.by(() => { for (let i = events.length - 1; i >= 0; i--) { if (events[i].kind === 'user') return events[i].seq; } return 0; });
  $effect(() => {
    const text = live; const gen = turnGen; const on = voice.auto;
    if (!on || !text) return;
    // (the live words of a turn an event began wait for its end as well)
    untrack(() => { if (!holding()) speakLive(text, gen); });
  });
  const modeValue = $derived(info?.permission_mode ?? caps?.current_mode ?? (info?.agent === 'codex' ? 'on-request' : 'default'));
  // Antigravity in the "ask" mode cannot ask: a declined call gets the "allow and retry" button — a rule in the project scope,
  // agy restart and a "continue" message
  let allowRetrying = $state<string | null>(null);
  /** "Allow and retry" the core's spending limit refused (402) — its words under the button, in a live region (not a passing toast: nothing
   *  was done, and the button is there to be pressed once the limit lets go) */
  let allowRefused = $state<{ id: string; text: string } | null>(null);
  async function allowRetry(toolUseId: string) {
    if (allowRetrying) return; allowRetrying = toolUseId; allowRefused = null;
    try { const r = await api.sessionAllowRetry(project, id, toolUseId); toast(t('agents.allowRetryDone', { rule: r.rule })); }
    catch (e) { const spent = spendRefusal(e, 'hl.r.allow'); if (spent) allowRefused = { id: toolUseId, text: spent }; else toast(msg(e), 'bad'); }
    finally { allowRetrying = null; }
  }
  /** a setting named for the engine this page shows (`shown`) and refused because the chat is on another by now: in the adapter's own sentence, without the prefix of
   *  the core — and what the page shows is read again */
  const set = <T,>(p: Promise<T>): Promise<T> => p.catch((e) => { if (!canSwitch || (e as { status?: number } | null)?.status !== 409) throw e; void refresh(); throw new Error(refusal(e)); });
  async function setModel(v: string | null, ctxWindow?: number | null) { if ((v || null) === (info?.model ?? null)) return; try { await set(api.sessionModel(project, id, v || null, ctxWindow ?? null, shown())); await refresh(); } catch (e) { draftState.error = msg(e); } }
  // The four requests of the "Mode and effort" form. They reject on an error — the form shows it in itself. Once the core
  // has taken a value the conversation holds it at once (`took`), and the re-read that follows confirms it or brings what
  // the core really kept: the re-read may fail on a bad network (`refresh` is silent about it), and the form, dropping its
  // own mark of the tap when the request ends, must not fall back to the value from before.
  const took = (patch: Partial<SessionInfo>) => { if (info) Object.assign(info, patch); };
  const applyMode = async (v: string) => { await set(api.sessionMode(project, id, v, shown())); took({ permission_mode: v }); await refresh(); };
  const applyEffort = async (v: string | null) => { await set(api.sessionEffort(project, id, v, shown())); took({ effort: v }); await refresh(); };
  const applyCache = async (v: string | null) => { await api.sessionCache(project, id, v); took({ cache_ttl: v }); await refresh(); };
  // the /mode and /effort commands have no form to report in: under the composer, as before
  async function setMode(v: string) { try { await applyMode(v); } catch (e) { draftState.error = msg(e); } }
  async function setEffort(v: string | null) { try { await applyEffort(v); } catch (e) { draftState.error = msg(e); } }
  // context: for Claude — get_context_usage, otherwise the adapter's estimate from the journal; the prompt cache
  // — from the last result
  const ctx = $derived<Ctx | null>((ctxProvider?.era === eraSeq && ctxProvider.agent === adapter.id ? ctxProvider : null) ?? adapter.context(caps, eraEvents, info?.model));
  // spending limits: a bar from 80 % of the workspace or total limit, red on "stop" and exhaustion
  const budget = $derived(data.budgetOf(project));
  // the live subscription limit chip — the last rate_limit_event (Claude as is, Codex normalized by agentd to the same shape)
  type LimitWin = { id: string; pct: number; resetsAt: number | null };
  // a window whose reset time has passed says nothing about the subscription now: a conversation left for three weeks kept
  // showing "5 h 99 %". Such windows are dropped; the minute tick re-evaluates an open chat when a window resets.
  let limTick = $state(0);
  $effect(() => { const h = setInterval(() => limTick++, 60_000); return () => clearInterval(h); });
  const limits = $derived.by(() => {
    void limTick; const nowS = Date.now() / 1000;
    const evs = eraEvents;
    for (let i = evs.length - 1; i >= 0; i--) {
      const e = evs[i]; if (e.kind !== 'rate_limit_event') continue;
      const inf = e.data?.rate_limit_info; if (!inf || typeof inf !== 'object') continue;
      const secs = (r: unknown) => (typeof r === 'number' ? (r > 1e10 ? Math.round(r / 1000) : r) : null);
      const all: LimitWin[] = Object.entries((inf.unifiedWindows ?? {}) as Record<string, any>).filter(([, w]) => w && typeof w.utilization === 'number').map(([id, w]) => ({ id, pct: Math.round(w.utilization * 100), resetsAt: secs(w.resetsAt) }));
      if (!all.length && typeof inf.utilization === 'number') all.push({ id: String(inf.rateLimitType ?? 'five_hour'), pct: Math.round(inf.utilization * 100), resetsAt: secs(inf.resetsAt) });
      if (!all.length) continue;
      const wins = all.filter(w => !w.resetsAt || w.resetsAt > nowS);
      if (!wins.length) return null;  // the latest report is about windows that have all reset
      const top = wins.reduce((a, b) => (b.pct > a.pct ? b : a));
      return { status: String(inf.status ?? 'allowed'), top, wins, plan: typeof inf.planType === 'string' ? inf.planType : null };
    }
    return null;
  });
  const winLabel = (id: string) => id === 'five_hour' ? t('lim.fiveHour') : id === 'seven_day' ? t('lim.sevenDay') : id === 'seven_day_opus' ? t('lim.sevenDayOpus') : id === 'seven_day_sonnet' ? t('lim.sevenDaySonnet') : /^w\d+$/.test(id) ? t('lim.hours', { n: Math.round(Number(id.slice(1)) / 60) }) : id;
  function resetIn(ts: number | null): string {
    if (!ts) return ''; const m = Math.round((ts * 1000 - Date.now()) / 60000); if (m <= 0) return t('lim.resetNow');
    return t('lim.resetIn', { t: m < 60 ? t('time.min', { n: m }) : m % 60 ? `${t('time.h', { n: Math.floor(m / 60) })} ${t('time.min', { n: m % 60 })}` : t('time.h', { n: Math.floor(m / 60) }) });
  }
  function limitMenu(el: HTMLElement) {
    if (!limits) return;
    menu.show(el, [{ header: true, label: t('lim.chipTitle') + (limits.plan ? ` · ${limits.plan}` : '') + (limits.status === 'rejected' ? ` · ${t('lim.chipRejected')}` : '') },
      ...limits.wins.map(w => ({ label: `${winLabel(w.id)} · ${w.pct}%`, hint: resetIn(w.resetsAt), on: () => {} })),
      { sep: true }, { icon: 'key', label: t('lim.chipAccounts'), on: () => { ui.section = 'settings'; ui.settingsTab = 'accounts'; } }]);
  }
  // The "Mode" form is one for the whole app and is drawn above it, not in this composer: modePanel mounts it into the
  // app root. This composer gives it its values — getters, so the open form follows them — and the two requests;
  // `panelKey` tells which composer the open form (or the open model picker) belongs to.
  const panelKey = {};
  const modesOpen = $derived(modePanel.owner === panelKey);
  let composerEl = $state<HTMLDivElement | undefined>(undefined);
  const panelSource: ModePanelSource = {
    get adapter() { return adapter; }, get caps() { return caps; }, get mode() { return modeValue; },
    get cacheTtl() { return info?.cache_ttl ?? null; },
    get anchor() { return composerEl ?? null; },
    setMode: applyMode, setCache: applyCache,
    toPermissions: () => { ui.settingsTab = 'perm'; ui.section = 'settings'; ui.popen = false; },
    // answered after the form was closed: there is no form to show it in
    lateError: (message) => { draftState.error = message; },
  };
  /** `toggle` — a button of the composer: pressed again it closes the form. A menu entry only opens. */
  function showModes(opener: HTMLElement | null, toggle = false) {
    skillsOpen = false; modelPicker.close(panelKey);
    const how = { opener, fallback: ta ?? null };
    if (toggle) modePanel.toggle(panelKey, panelSource, how); else modePanel.open(panelKey, panelSource, how);
  }
  onDestroy(() => { modePanel.close(panelKey); modelPicker.close(panelKey); });
  // The model picker is one for the whole app as well: modelPicker mounts it into the app root. It sends nothing while it is
  // open; what was chosen in it comes back when it closes — `applyPick`, one request per setting that changed. The chip of the
  // composer names what the conversation has now: the model, the effort, the speed, the route.
  const pickerOpen = $derived(modelPicker.owner === panelKey);
  /** The route of the conversation in one word; null while it is not known — the conversation or the accounts are not read
   *  yet: a wrong word is worse than none. */
  const routeNow = $derived.by(() => { if (!info) return null; const on = engNext ? engNext.account : info.account; if (!on) return 'gate' as const; const a = data.accounts.find(x => x.id === on); return a ? routeKind(a) : null; });
  /** How the route stands, for the colour of its word on the chip: the live limit of the subscription, or a limit hit. */
  const routeLvl = $derived(engNext ? (engNext.account && data.accountsBlocked[engNext.account] ? 'bad' : '') : info?.account && (limits?.status === 'rejected' || !!data.accountsBlocked[info.account]) ? 'bad' : info?.account && limits && (limits.status === 'allowed_warning' || limits.top.pct >= 80) ? 'warn' : '');
  /** The chip in full: in a narrow composer its parts give way, and a route that warns is a dot there (app.css) — the words are in its hint and in its
   *  name for a screen reader */
  const nextModel = $derived.by(() => { const n = engNext; if (!n) return ''; if (!n.model) return t('agents.modelDefault'); const id2 = n.model.replace(/^agentverse-gate\//, ''); return (data.gateCatalog[project] ?? []).find(m => m.id === id2)?.name ?? shortModel(id2); });
  const chipSays = $derived(engNext && nextAdapter ? [`${adapter.name} → ${nextAdapter.name}`, nextModel, engNext.effort ?? '', routeNow ? t('mk.kind.' + routeNow) : ''].filter(Boolean).join(' · ') : [adapter.modelLabel(info?.model, caps), info?.effort && (caps?.features?.effort ?? true) ? info.effort : '', info?.service_tier ? t('mk.fast') : '',
    routeNow ? t('mk.kind.' + routeNow) + (routeLvl && limits ? ` — ${winLabel(limits.top.id)} ${limits.top.pct}%` : '') : ''].filter(Boolean).join(' · '));
  /** Has the conversation turns of its own, or a talk by voice at least. Unknown counts as yes: an engine is not changed, and nothing is removed, on a guess. */
  const hasTurns = $derived(!info || (info.usage?.turns ?? 0) > 0 || !!info.last_text || !!info.imported || (info.pending ?? 0) > 0 || (info.queued?.length ?? 0) > 0 || info.status === 'working' || info.status === 'waiting' || !!info.voice_call || events.some(e => e.kind === 'user' || e.kind === 'assistant' || e.kind === 'voice_talk'));
  /** the adapter can take this chat to another engine; one from before cannot: a model of another engine opens a new chat, as it did */
  const canSwitch = $derived(Number(caps?.engine_switch ?? 0) >= 1);
  /** the engine this page shows, told with a setting of it: a chat that has gone to another meanwhile refuses the setting (an adapter from before gets the body it had) */
  const shown = () => (canSwitch ? info?.agent : undefined);
  /** Why the chat cannot go to that engine, where the app knows it by the catalog: a dispatcher is only what the catalog says an engine can be. The rest is the
   *  adapter's to judge, at the choice and again at the move — its 409 is shown in its own words */
  function engineRefused(engine: string): string {
    const b = data.botOf(info); if (!b || b.mode !== 'dispatcher') return '';
    return botModes(data.engines[project]?.find(e => e.id === engine), engine).includes('dispatcher') ? '' : t('eng.dispatcher', { engine: engineTitle(engine), bot: b.name, cur: adapter.name });
  }
  /** A choice asked of the core, or taken back (`next` null); what waits then is in the record at once, whatever the re-read that follows brings (`took`). An
   * older core has no such path: it answers with its page, not with a word of a switch */
  async function askEngine(p: string, sid: string, next: EngineChoice | null): Promise<'same' | 'now' | 'message' | 'dropped'> {
    const r = next ? await api.sessionEngine(p, sid, next) : null; const word = r ? r.switched : typeof (await api.sessionEngineBack(p, sid))?.dropped === 'boolean' ? 'dropped' : undefined;
    if (!word) throw new Error(t('eng.noCore'));
    if (typeof r?.note === 'string' && r.note) toast(r.note.slice(0, 400), 'info');
    if (project === p && id === sid) took({ engine_next: word === 'message' ? r?.engine_next : undefined });
    return word;
  }
  let engBusy = $state(false);
  /** a bot's record as an edit of it gives it back, in its place */
  async function editBot(b: Bot, patch: BotBody) { const next = await agents.botUpdate(b.id, patch); if (next?.id === b.id) data.bots = data.bots.map(x => (x.id === b.id ? next : x)); }
  /** a press of the line over the field: one at a time, and a message waits for it as for a choice. The press goes with what it was about — the keyboard's
   *  focus is in the field then */
  const engineDo = (f: () => Promise<unknown>) => { if (engBusy) return; engBusy = true; draftState.error = ''; return engineGoes(async () => { try { await f(); } catch (e) { draftState.error = refusal(e); engFailed = true; } finally { await refresh(); engBusy = false; await tick(); if (!touch() && document.activeElement === document.body) ta?.focus(); } }); };
  /** the choice taken back: of a bot's main chat — with the bot, by the edit the service names for it */
  const dropEngine = () => (mainOf ? editBot(mainOf, engineSwitchOf(mainOf.engine_switch)?.back ?? { agent: info!.agent }) : askEngine(project, id, null));
  const cancelEngine = () => engineDo(dropEngine);
  const engineNoWait = () => engineDo(() => askEngine(project, id, { agent: engNext!.agent, wait_tasks: false }));
  /** Back to the engine just left, which goes on with its own conversation: the adapter has what the chat had there, the core finds the sign-in — the one it was
   *  on, unless its limit is used up or it is gone by now. A bot's main chat — with the bot, in the words of its record: '' — the pool, `gate` — the gate */
  const engineReturn = () => engineDo(async () => {
    const l = engLeft!; const b = mainOf; if (!b) { await askEngine(project, id, { agent: l.agent, ...(info?.bot ? { scope: 'chat' as const } : {}) }); return; }
    const sw = engineSwitchOf(b.engine_switch); await editBot(b, sw?.from === l.agent ? sw.back : { agent: l.agent, model: l.model ?? '', account: l.account === '' ? 'gate' : data.accounts.some(a => a.id === l.account) ? l.account! : '' });
  });
  /** of a bot's chat: how the bot is checked on that engine, where it is not as here */
  const engineWarn = (engine: string) => (info?.bot ? botEngineWarn(data.engines[project], adapter.id, engine) : '');
  const pickerSource: ModelPickerSource = {
    get project() { return project; }, get adapter() { return adapter; }, get caps() { return caps; },
    // (the gate the owner chose is '' in the record, none chosen — null: one route)
    get model() { return info?.model ? rowModel(caps, info.model) : null; }, get effort() { return info?.effort ?? null; }, get tier() { return info?.service_tier ?? null; }, get account() { return info?.account || null; },
    get started() { return hasTurns; }, get working() { return status === 'working' || status === 'waiting'; },
    // A worker keeps its engine; so does a chat of a bot while its adapter or the service is one from before (then the bot's form alone changes the engine). A chat
    // of the "Chat" section is made by that section's own form, with its own list: another engine is chosen there.
    get fixedEngine() { return project === data.chat?.project || info?.bot?.kind === 'worker' || ((!!info?.bot || !!inboxBot) && !(canSwitch && data.knows('engine_switch') === true)); },
    get canSwitch() { return canSwitch; }, get canNew() { return !info?.bot; }, get next() { return engNext; }, get left() { return engineLeftOf(info); }, refused: engineRefused, warn: engineWarn,
    get anchor() { return composerEl ?? null; },
    apply: (c) => (c.engine === undefined ? applyPick(c) : engineGoes(() => applyPick(c))), startOn: startOnEngine,
    toAccounts: () => { ui.settingsTab = 'accounts'; ui.section = 'settings'; ui.popen = false; },
  };
  function showPicker(focus: 'search' | 'effort', opener: HTMLElement | null, toggle = false) {
    skillsOpen = false; modePanel.close(panelKey);
    const how = { focus, opener, fallback: ta ?? null };
    if (toggle) modelPicker.toggle(panelKey, pickerSource, how); else modelPicker.open(panelKey, pickerSource, how);
  }
  /** The account first — the core restarts the process with the same history —, then the model, the effort, the speed. An
   *  error stops the rest and is shown under the composer: the picker is closed by then. */
  async function applyPick(c: PickChange) {
    // The conversation these requests are for is named once: a prop read after an `await` is the prop of then — the owner may
    // have opened another conversation meanwhile.
    const p = project, sid = id; const here = () => project === p && id === sid; const on = shown();
    //  another engine for this chat: its next message goes there
    if (c.engine) {
      const n = c.engine, b = data.botOf(info); draftState.error = '';
      const failed = (e: unknown) => { draftState.error = refusal(e); engFailed = true; };
      // The main chat of a bot: the engine is the bot's — its new chats and its jobs go there too —, so the service changes the bot's record and marks this chat;
      // asked first (BotEngineAsk.svelte). Any other chat of it: that chat alone
      if (b && b.chat_session === sid) {
        const give = async () => { await editBot(b, { agent: n.engine, model: n.model ?? '', effort: n.effort ?? '', account: n.account || 'gate' }); if (here()) await refresh(); };
        // (the bot is on that engine already and its main chat on the way there: another model or sign-in of it is no new question)
        if (b.agent === n.engine) { try { await give(); } catch (e) { failed(e); } return; }
        const ask = { bot: b, engine: n.engine, model: n.model ? ` · ${shortModel(n.model.replace(/^agentverse-gate\//, ''))}` : '', warn: engineWarn(n.engine), go: give };
        ui.engineAsk = ask; botEngine.load().catch(() => { if (ui.engineAsk !== ask) return; ui.engineAsk = null; draftState.error = t('eng.unloaded'); });
        return;
      }
      try {
        const r = await askEngine(p, sid, { agent: n.engine, account: n.account, model: n.model, context_window: n.context, effort: n.effort, ...(b ? { scope: 'chat' as const } : {}) });
        // (the chat went there while the window was open: it is on that engine, and what it runs with goes by the usual doors)
        if (r === 'same') { await api.sessionModel(p, sid, n.model, n.context, n.engine); if (n.effort) await api.sessionEffort(p, sid, n.effort, n.engine); }
      } catch (e) { failed(e); }
      if (here()) { try { await refresh(); } catch {} }
      return;
    }
    // The account goes first: the model has to be one the route in force serves (a model of the proxy is no model of a
    // subscription). The process the core has just started may not answer yet: what follows a restart is asked twice.
    const moved = c.account !== undefined;
    const ask = async (f: () => Promise<unknown>) => { try { await f(); } catch (e) { if (!moved) throw e; await new Promise(r => setTimeout(r, 1500)); await f(); } };
    try {
      // (its own engine chosen again: the choice that waited is taken back)
      if (c.engine === null) await dropEngine();
      if (c.account !== undefined) { await api.sessionAccount(p, sid, c.account); if (here()) took({ account: c.account }); }
      if (c.model !== undefined) { const m = c.model; await ask(() => set(api.sessionModel(p, sid, m.value, m.context, on))); if (here()) took({ model: m.value }); }
      if (c.effort !== undefined) { const v = c.effort; await ask(() => set(api.sessionEffort(p, sid, v, on))); if (here()) took({ effort: v }); }
      if (c.tier !== undefined) { const v = c.tier; await ask(() => set(api.sessionTier(p, sid, v, on))); if (here()) took({ service_tier: v }); }
    } catch (e) { draftState.error = c.engine === null ? refusal(e) : msg(e); engFailed = c.engine === null; }
    if (here()) { try { await refresh(); } catch {} }
    if (c.account !== undefined) void data.loadWs();
  }
  /** A model of another engine: a new conversation of that engine in this workspace, on the route of the row; the draft goes
   *  with the owner. A conversation that never had a turn is not left behind — that is how its engine "changes". */
  async function startOnEngine(s: PickStart) {
    // (named once, as in `applyPick`: after the new conversation is opened the props of this composer are the new one's)
    const p = project, sid = id; const empty = !!info && !hasTurns && !pickerSource.fixedEngine && scheduled.length === 0 && !draftState.waits;   // (a message waiting for its hour is a reason to keep it, and so is one that waits for its files)
    const st = await agents.settings().catch(() => null);
    const mode = (st as any)?.defaults?.[`perm_${s.engine}`] || undefined;
    const cache_ttl = s.engine === 'claude' ? ((st as any)?.defaults?.cache_claude || undefined) : undefined;
    const made = await api.sessionCreate(p, { agent: s.engine, title: s.engine === 'codex' ? 'Codex' : s.engine === 'claude' ? 'Claude' : engineTitle(s.engine), permission_mode: mode, model: s.model ?? undefined, account: s.account, cwd: empty ? info?.cwd : undefined, cache_ttl: cache_ttl === 'auto' ? undefined : cache_ttl });
    // a model of the proxy brings its window with it, as a pick in a running conversation does
    if (s.model && s.context) await api.sessionModel(p, made.id, s.model, s.context).catch(() => {});
    if (s.effort) await api.sessionEffort(p, made.id, s.effort).catch(() => {});
    const carry = !draftState.editing && !draftState.waits && (!!draftState.text.trim() || draftState.images.length > 0 || draftState.files.length > 0);
    if (carry) { const next = codeDraft(`agents.draft.${p}:${made.id}`); next.text = draftState.text; next.images = draftState.images; next.files = draftState.files; draftState.text = ''; draftState.images = []; draftState.files = []; }
    await data.loadWs(); ui.open({ project: p, kind: 'session', id: made.id });
    toast(t(carry ? 'mk.startedDraft' : 'mk.started', { engine: engineTitle(s.engine), model: s.model ?? t('agents.modelDefault') }));
    if (empty && made.id !== sid) { try { await api.sessionDelete(p, sid); await data.loadWs(); } catch {} }
  }
  // skills in the conversation: a per-session choice in the browser; the texts of ones not yet sent go as a block before
  // the message
  let skillsOpen = $state(false); let skillsAll = $state<Skill[]>([]); let skillSel = $state<string[]>([]); let skillSent = $state<string[]>([]);
  /** The engine they went to, and the choice they went with when the chat was not there yet: another engine has not read them, nor has the same one in a
   *  conversation it begins anew (a return goes on with the one it had). '' — kept from before a chat could change its engine: they went to the only
   *  engine the chat had */
  let skillSentTo = $state(''); let skillSentAt = $state(0);
  /** …so these of them the engine of the next message has read */
  const skillsRead = $derived.by(() => { const n = engNext, on = info?.agent ?? 'claude', to = skillSentTo, at = skillSentAt, sent = skillSent, era = eraSeq; return (n ? to === n.agent && (n.back || at === n.at) : to ? to === on : !era) ? sent : []; });
  function skillsLoad() { const s = skillsOf(id); skillSel = s.selected; skillSent = s.sent; skillSentTo = s.to; skillSentAt = s.at; }
  function skillsPersist() { keepSkills(id, { selected: skillSel, sent: skillSent, to: skillSentTo, at: skillSentAt }); }
  /** the skills a message with files takes along: it may go when another chat is on the screen; null — none it has not read */
  function skillsGo() { const names = draftState.editing ? [] : skillSel.filter(n => !skillsRead.includes(n)); return names.length ? { names, sent: [...skillsRead], to: engNext?.agent ?? info?.agent ?? 'claude', at: engNext?.at ?? 0 } : null; }
  $effect(() => { id; skillsLoad(); });
  /** why the catalog did not come (null — it has not answered yet): said in its place — "the skills catalog is empty" would send the owner to make anew what
  he has */
  let skillsErr = $state<string | null>(null);
  /** …and what was picked when the window opened stands there by name, to be taken off: one that has not gone yet goes with the next message, and without the
   *  catalog that message goes nowhere */
  let skillsLeft = $state<{ name: string; description: string }[]>([]);
  async function skillsOpenToggle() {
    modePanel.close(panelKey); modelPicker.close(panelKey); skillsOpen = !skillsOpen; if (!skillsOpen || skillsAll.length) return;
    skillsLeft = skillSel.map((name) => ({ name, description: '' }));
    try { skillsAll = (await agents.skills()).skills; skillsErr = ''; } catch (e) { skillsErr = msg(e); }
  }
  function toggleSkill(name: string) {
    skillSel = skillSel.includes(name) ? skillSel.filter((x) => x !== name) : [...skillSel, name]; skillsPersist();
    if (adapter.id === 'claude' && skillSel.length) agents.skillsMaterialize(project, skillSel).catch(() => {});
  }
  /** An owner's message with a skills block is folded in the feed: the skill names and the question itself. And the files that came with it, by their names: what is
   *  written of them for the model is never shown. (`own` — it is the owner's: what a bot writes names no files so) */
  // (…and what he replied to in a messenger, or has forwarded there, msgFence.ts)
  function userParts(text: string, own: boolean): { skills: string[]; text: string; reports: boolean; files: ReturnType<typeof readFiles>['files']; talk: TalkPart[] } {
    // the service's note about the report box stands last; the skills block, if any, is in front as before
    const r = withoutReportsNote(text), f = own ? readFiles(r.text.trim()) : { words: r.text.trim(), files: [] }, tk = own ? readTalk(f.words) : { words: f.words, parts: [] }; text = tk.words;
    if (!withSkills(text)) return { skills: [], text, reports: r.note, files: f.files, talk: tk.parts };
    const i = text.lastIndexOf('\n---\n'); const head = i >= 0 ? text.slice(0, i) : text, said = i >= 0 ? text.slice(i + 5).trim() : '';
    // (…behind skills too the names alone are no words)
    return { skills: Array.from(head.matchAll(/^## (\S+)/gm)).map((m) => m[1]), text: said === files.namesOf(f.files) ? '' : said, reports: r.note, files: f.files, talk: tk.parts };
  }
  /** "Send this message to a channel": the owner's own action; the channel is always picked, never assumed */
  function toChannel(el: HTMLElement, e: SessionEvent) {
    menu.show(el, [{ header: true, label: t('ntf.shareTo') }, ...notify.channels.filter(c => c.enabled).map(c => ({ icon: kindIcon(c.kind), label: `${kindName(c.kind)} · ${c.name}`, on: async () => {
      try { await agents.notifyShare({ channel: c.id, project, session: id, seq: e.seq, title: info?.label || info?.title || '' }); toast(t('ntf.shared', { name: c.name }), 'info'); } catch (er) { toast(msg(er), 'bad'); }
    } }))]);
  }
  let thinkingInput = $state('');
  let customOpen = $state(false);
  $effect(() => { thinkingInput = info?.max_thinking_tokens ? String(info.max_thinking_tokens) : ''; if (info?.max_thinking_tokens) customOpen = true; });
  async function applyThinking() { const n = parseInt(thinkingInput, 10); try { await set(api.sessionThinking(project, id, Number.isFinite(n) && n > 0 ? n : null, shown())); await refresh(); } catch (e) { draftState.error = msg(e); } }
  function ctxMenu(el: HTMLElement) {
    if (!ctx) return;
    const cats = (ctx as any).categories as { name: string; tokens: number }[] | undefined;
    menu.show(el, [{ header: true, label: t('cmp.contextDetails', { used: fmtTokens(ctx.used), window: fmtTokens(ctx.window), pct: ctx.pct }) + (ctx.threshold ? ` · ${t('cmp.autoCompactAt', { n: fmtTokens(ctx.threshold) })}` : '') },
      ...(cats ?? []).map(c => ({ label: c.name, hint: fmtTokens(c.tokens), on: () => {} })),
      ...(cache ? [{ sep: true }, { icon: 'refresh', label: t('cmp.cacheLine', { read: fmtTokens(cache.read), write: fmtTokens(cache.write) }), hint: cache.ttl ? `${cache.oneH ? t('cmp.cache1h') : t('cmp.cache5m')} · ${cacheLeft > 0 ? mmss(cacheLeft) : t('cmp.cacheExpired')}` : '', on: () => {} }] : []),
      ...(adapter.supportsCompact && !engNext ? [{ sep: true }, { icon: 'refresh', label: '/compact', hint: t('cmp.contextFull'), on: () => sendText('/compact') }, { icon: 'info', label: '/context', on: () => sendText('/context') }] : [])]);
  }
  const lastResult = $derived([...eraEvents].reverse().find(e => e.kind === 'result' && e.num_turns !== 0 && e.usage));
  const cache = $derived.by(() => {
    const r = lastResult; if (!r) return null; const u = r.usage;
    const read = u.cache_read_input_tokens ?? u.cachedInputTokens ?? 0, write = u.cache_creation_input_tokens ?? 0;
    if (!read && !write) return null;
    const oneH = (u.cache_creation?.ephemeral_1h_input_tokens ?? 0) > 0; const ttl = adapter.id === 'claude' ? (oneH ? 3600 : 300) : 0;
    return { read, write, oneH, ttl, at: r.ts as number };
  });
  const cacheLeft = $derived(cache?.ttl ? Math.max(0, cache.at + cache.ttl * 1000 - now) : -1);
  const mmss = (ms: number) => `${Math.floor(ms / 60000)}:${String(Math.floor((ms % 60000) / 1000)).padStart(2, '0')}`;
  // slash commands and "@" files — a popup above the input field; /model /effort /mode are intercepted and go
  // through the session API
  /** short screen (phone in landscape) — up to three lines; and so with the keyboard up while files or pictures stand over the words: "Send" stays in sight */
  function autoGrow() { if (!ta) return; const low = window.innerHeight < 480 || (document.documentElement.hasAttribute('data-kbd') && draftState.files.length + draftState.images.length > 0); ta.style.height = 'auto'; ta.style.height = Math.min(ta.scrollHeight, low ? 72 : 180) + 'px'; }
  function onInput() { histIdx = null; autoGrow(); updatePopup(); }
  /** Design Mode: an element from the agent browser — text at the cursor position and a screenshot crop as an attachment; accepted only by the composer of
   *  the selected session */
  function onDesignPick(ev: Event) {
    const d = (ev as CustomEvent).detail as { text: string; image?: { name: string; type: string; data: string }; handled: boolean };
    if (!d || d.handled || !ui.sel || !same(ui.sel, { project, kind: 'session', id })) return;
    d.handled = true; if (d.image && held()) return;
    insertText(d.text);
    if (d.image) { try { addGiven([{ f: bytesOf(d.image), folder: false }]); } catch {} }
  }
  $effect(() => { window.addEventListener('agents:design', onDesignPick); return () => window.removeEventListener('agents:design', onDesignPick); });
  /** Dictation: text at the cursor position, the cursor after it; on touch the field is not focused so the keyboard does not
   *  pop up */
  /** Voice command from dictation: a short command phrase is executed, the rest is inserted as text */
  async function voiceCommand(cmd: VoiceCommand): Promise<boolean> {
    switch (cmd.kind) {
      case 'text': insertText(cmd.text); return true;
      // (one with files says by itself what it waits for)
      case 'send': if (!draftState.text.trim() && !draftState.images.length && !draftState.files.length) { toast(t('vc.nothingToSend'), 'bad'); return true; } if (await send() !== false && !draftState.files.length) toast(t('vc.sent')); return true;
      case 'stop': if (!working) { toast(t('vc.notRunning'), 'bad'); return true; } await interrupt(); toast(t('vc.stopped')); return true;
      case 'allow': case 'deny': {
        const p = pendingRequest; if (!p) { toast(t('vc.noRequest'), 'bad'); return true; }
        // (a question is answered, not allowed: a bare "allow" would give it back to the agent without an answer)
        if (cmd.kind === 'allow' && p.question) { toast(t('ux.answerRequired'), 'bad'); return true; }
        if (await actions.permission(project, id, { request_id: p.request_id, behavior: cmd.kind })) toast(t(cmd.kind === 'allow' ? 'vc.allowed' : 'vc.denied')); return true;
      }
      case 'clear': if (held()) return true; draftState.text = ''; draftState.images = []; files.detachAll(DRAFT); toast(t('vc.cleared')); return true;
      case 'read': {
        const last = [...events].reverse().find(e => e.kind === 'assistant' && !e.local && (e.content ?? []).some((b: any) => b.type === 'text' && b.text?.trim()));
        if (!last) { toast(t('vc.noReply'), 'bad'); return true; }
        const text = (last.content ?? []).filter((b: any) => b.type === 'text').map((b: any) => b.text ?? '').join('\n');
        await speakMsg(`${id}:${last.seq}`, text); return true;
      }
      case 'new': {
        const ws = matchProject(cmd.arg ?? '', data.running.map(p => p.name));
        if (!ws) { toast(t('vc.noWorkspace', { name: cmd.arg ?? '' }), 'bad'); return true; }
        toast(t('vc.creating', { ws })); await actions.createSession(ws, 'claude'); return true;
      }
    }
    return false;
  }
  function insertText(text: string) {
    const cur = typed(); const s = ta?.selectionStart ?? cur.length, e = ta?.selectionEnd ?? cur.length;
    const r = insertAt(cur, [s, e], text); type(r.value);
    tick().then(() => { if (ta) { try { ta.setSelectionRange(r.caret, r.caret); } catch {} if (!touch()) ta.focus(); } autoGrow(); });
  }
  // Interim text of streaming dictation: a region in the field that every update replaces whole
  let interim: Interim | null = null;
  function onPartial(text: string) {
    const cur = typed(); const s = ta?.selectionStart ?? cur.length, e = ta?.selectionEnd ?? cur.length;
    const r = applyInterim(cur, [s, e], interim, text); type(r.value); interim = r.region;
    tick().then(() => { if (ta) { try { ta.setSelectionRange(r.caret, r.caret); } catch {} } autoGrow(); });
  }
  function onVoice(text: string) {
    if (interim) onPartial('');   // the result replaces the interim text; a command is executed without a trace in the field
    const cmd = parseCommand(text);
    if (cmd) { voiceCommand(cmd).catch(e => toast(msg(e), 'bad')); return; }
    insertText(text);
  }
  function updatePopup() {
    if (draftState.waits) { popup = null; return; }
    const pos = ta?.selectionStart ?? draftState.text.length; const before = draftState.text.slice(0, pos);
    const slash = before.match(/^\/([\w-]*)$/);
    if (slash) {
      if (engNext) { popup = null; return; }
      const q = slash[1].toLowerCase();
      const items = adapter.commands(caps).filter(c => c.name.toLowerCase().startsWith(q)).slice(0, 14).map(c => ({ label: '/' + c.name, hint: c.hint, desc: c.desc, insert: '/' + c.name + ' ' }));
      popup = items.length ? { kind: 'cmd', items, sel: 0, start: 0, end: pos } : null; return;
    }
    const at = before.match(/(?:^|\s)@([^\s@]*)$/);
    if (at && adapter.supportsFiles) { const q = at[1]; const start = pos - q.length - 1; popup = { kind: 'file', items: popup?.kind === 'file' ? popup.items : [], sel: 0, start, end: pos, loading: true }; fetchFiles(q, start, pos); return; }
    popup = null;
  }
  let fileReq = 0;
  async function fetchFiles(q: string, start: number, end: number) {
    const n = ++fileReq;
    try {
      let paths: string[] = [];
      if (adapter.id === 'claude' && info?.alive) { try { const r = await api.sessionControl(project, id, { subtype: 'file_suggestions', query: q }); paths = ((r?.response ?? r)?.suggestions ?? []).map((x: any) => x.path); } catch {} }
      if (!paths.length) { const r = await api.fsFind(project, info?.cwd ?? '', q); paths = r.suggestions.map(x => x.path); }
      if (n !== fileReq || popup?.kind !== 'file') return;
      popup = { kind: 'file', items: paths.slice(0, 14).map(x => ({ label: x, insert: '@' + x + ' ' })), sel: 0, start, end, loading: false };
    } catch { if (popup?.kind === 'file') popup = { ...popup, loading: false }; }
  }
  function pickPopup(it: { insert: string }) {
    if (!popup) return; const caret = popup.start + it.insert.length;
    draftState.text = draftState.text.slice(0, popup.start) + it.insert + draftState.text.slice(popup.end); popup = null;
    tick().then(() => { ta?.focus(); ta?.setSelectionRange(caret, caret); autoGrow(); updatePopup(); });
  }
  function onKey(e: KeyboardEvent) {
    if (popup) {
      if (e.key === 'ArrowDown') { e.preventDefault(); popup.sel = (popup.sel + 1) % Math.max(1, popup.items.length); return; }
      if (e.key === 'ArrowUp') { e.preventDefault(); popup.sel = (popup.sel - 1 + popup.items.length) % Math.max(1, popup.items.length); return; }
      if ((e.key === 'Enter' || e.key === 'Tab') && popup.items.length) { e.preventDefault(); pickPopup(popup.items[popup.sel]); return; }
      if (e.key === 'Escape') { e.preventDefault(); popup = null; return; }
    }
    if (e.key === 'Enter' && !e.shiftKey && !e.isComposing) { if (touch()) return; e.preventDefault(); send(); }
    // ↑/↓ in an empty field browse your past messages; Tab outside autocompletion moves the
    // focus.
    if ((e.key === 'ArrowUp' || e.key === 'ArrowDown') && !draftState.waits && hist.length && (histIdx != null || (!draftState.text.trim() && e.key === 'ArrowUp'))) {
      e.preventDefault();
      const next = e.key === 'ArrowUp' ? (histIdx == null ? hist.length - 1 : Math.max(0, histIdx - 1)) : (histIdx == null ? null : histIdx + 1);
      if (next == null || next >= hist.length) { histIdx = null; draftState.text = ''; } else { histIdx = next; draftState.text = hist[next]; }
      tick().then(autoGrow); return;
    }
    if (e.key === 'Escape') { e.preventDefault(); if (draftState.editing) cancelEdit(); else if (working) interrupt(); return; }
  }
  /** Command from the line: local ones (model, effort, mode) — through the session API; the rest for Claude — to the CLI itself (/compact,
   *  /context, /cost…). */
  async function runCommand(name: string, arg: string): Promise<boolean> {
    const cmd = adapter.commands(caps).find(c => c.name === name);
    if (cmd?.local) {
      if (name === 'model') { await setModel(arg || null); return true; }
      if (name === 'effort') { if (arg && !adapter.effortsAll.includes(arg)) { draftState.error = t('cmp.badArg', { v: arg }); return true; } await setEffort(arg === 'auto' ? null : arg || null); return true; }
      if (name === 'mode') { if (!adapter.modes(caps).some(m => m.value === arg)) { draftState.error = t('cmp.badArg', { v: arg }); return true; } await setMode(arg); return true; }
    }
    if (!cmd && adapter.id === 'codex' && !engNext) { draftState.error = t('cmp.unknownCmd', { agent: adapter.name, cmd: '/' + name }); return true; }
    return false;
  }
  function sendText(s: string) { if (held()) return; draftState.text = s; send(); }
  /** The popup above the composer is no taller than the free space between the screen header and the composer (on the phone the first item
   *  otherwise went under the header). In a narrow card of the canvas (there the composer's status and buttons wrap, it is rows high) and in
   *  the column of a low screen (the queue, the bot's inbox, the notices are over the field there, and the column may scroll) it stands over
   *  the field, not over the whole composer, as high as the room between the field and what cuts it on the way up (the card, the area of the
   *  section) — all of it seen; the column does not cut it while it is open (the CSS below) and shows its end again once it is gone.
   *  `always: false` — only there: the list of commands keeps its 300 px elsewhere. A tabletop (`data-lower`): the composer is on the lower
   *  half, and so is what pops over its field — the half of the field and of the button it came from: over the field, no higher than the end
   *  of the fold (the composer goes to the bottom of the half meanwhile, app.css), scrolling in itself when it is higher; with the keyboard
   *  up (`data-kbd`) the halves give way, and it stands over the field in what is seen. */
  function fitAbove(el: HTMLElement, always: boolean = true) {
    const comp = el.parentElement as HTMLElement | null;
    const side = () => !!comp?.parentElement?.hasAttribute('data-side-lower');
    const lower = () => !!comp?.parentElement?.hasAttribute('data-lower');
    const overField = () => { const card = comp?.closest<HTMLElement>('.card'); return comp && (side() || lower() || (card && card.clientWidth <= 240)) ? comp.querySelector<HTMLElement>(':scope > .composer-input') : null; };
    const fit = () => {
      if (!comp) return;
      let top = (document.querySelector('.main .top') as HTMLElement | null)?.getBoundingClientRect().bottom ?? 0;
      if (lower() && fold.span === 'tabletop' && !document.documentElement.hasAttribute('data-kbd')) top = Math.max(top, fold.at + fold.size);
      const field = overField();
      if (field) {
        for (let a = comp.parentElement; a && a !== document.body; a = a.parentElement) if (getComputedStyle(a).overflowY !== 'visible') top = Math.max(top, a.getBoundingClientRect().top);
        el.style.bottom = `${comp.clientHeight - field.offsetTop + 6}px`;
        el.style.maxHeight = `${Math.max(48, Math.min(always ? Infinity : 300, Math.floor(field.getBoundingClientRect().top - top - 12)))}px`;
        return;
      }
      el.style.removeProperty('bottom');
      if (always) el.style.maxHeight = `${Math.max(48, Math.floor(comp.getBoundingClientRect().top - top - 12))}px`; else el.style.removeProperty('max-height');
    };
    // (the keyboard of iOS moves the composer without resizing it or the window: the visual viewport says it)
    fit(); const ro = new ResizeObserver(fit); if (comp) { ro.observe(comp); const f = comp.querySelector(':scope > .composer-input'); if (f) ro.observe(f); } window.addEventListener('resize', fit); window.visualViewport?.addEventListener('resize', fit);
    return { destroy() {
      ro.disconnect(); window.removeEventListener('resize', fit); window.visualViewport?.removeEventListener('resize', fit);
      // the column scrolls again (it did not while the list was open): its end — the field the owner typed in — is in view, not its top
      if (comp && side()) requestAnimationFrame(() => requestAnimationFrame(() => { if (comp.scrollHeight > comp.clientHeight + 1) comp.scrollTop = comp.scrollHeight; }));
    } };
  }
  function popoverFocus(el: HTMLElement) {
    tick().then(() => (el.querySelector('button:not(:disabled), input') as HTMLElement | null)?.focus({ preventScroll: true }));
  }
  function popoverKeys(e: KeyboardEvent) { if (e.key === 'Escape') { e.stopPropagation(); skillsOpen = false; ta?.focus(); } }
  // ---- workspace bots: the bot's own tools and the events about its workers are lines of the feed, not tool cards and
  // not the owner's bubbles
  /** A worker by the id the bot used (the full one or its first 8 characters): its session in this workspace */
  const workerOf = (wid: string | undefined | null) => (wid ? (data.project(project)?.sessions ?? []).find(s => s.id === wid || (wid.length >= 8 && s.id.startsWith(wid))) ?? null : null);
  const workerTitle = (wid: string | undefined | null, fallback = '') => { const s = workerOf(wid); return s ? (s.label || s.title) : (fallback || (wid ?? '').slice(0, 8)); };
  /** The worker opens next to its bot (the section of bots); without a known bot — in "Workspaces" */
  function openWorker(wid: string | undefined | null) {
    if (!wid) return; const full = workerOf(wid)?.id ?? wid;
    const botId = info?.bot?.id ?? workerOf(wid)?.bot?.id;
    if (botId && data.bot(botId)) ui.openBot(botId, full); else ui.goto({ project, kind: 'session', id: full });
  }
  /** The conversation a tool of the bot answered about: the full id its result names — never a guess from the first
   *  characters the bot gave, two conversations may share them; its title as the workspace has it, else as the result has
   *  it. Null while there is no result. */
  function convAnswered(out: Record<string, any> | null): { id: string; title: string; known: boolean } | null {
    const id = typeof out?.conversation === 'string' ? out.conversation : ''; if (!id) return null;
    const s = (data.project(project)?.sessions ?? []).find(x => x.id === id) ?? null;
    return { id, title: s ? s.label || s.title : typeof out?.title === 'string' && out.title ? out.title : id.slice(0, 8), known: !!s };
  }
  /** That conversation, by its full id: one of the bot's own workers and another living conversation of the bot (its
   *  common chat, one the owner opened next to it — the bot reads them with the same tools) open next to it; any other —
   *  in "Workspaces", it is not the bot's */
  function openConv(id: string) {
    const s = (data.project(project)?.sessions ?? []).find(x => x.id === id); if (!s) return;
    if (s.bot?.kind === 'worker' && s.bot.id === info?.bot?.id) { openWorker(s.id); return; }
    const own = s.bot?.kind === 'chat' && s.bot.id === info?.bot?.id ? data.bot(s.bot.id) : null;
    if (own && liveIds(own).has(s.id)) { ui.openBot(own.id, own.chat_session === s.id ? 'chat' : s.id); return; }
    ui.goto({ project, kind: 'session', id: s.id });
  }
  /** A conversation a line or an event names is a link only when it is one of this bot's conversations the app has (its record names it) —
   *  its title as the tree has it; null — any other: its name is text */
  function threadHere(cid: unknown): { id: string; title: string } | null {
    const b = ownBot; if (!b || typeof cid !== 'string' || !liveIds(b).has(cid)) return null;
    const s = (data.project(project)?.sessions ?? []).find(x => x.id === cid);
    // (the bot's common chat is "Main chat", as the tree, its hint and the call's notification name it — not its session's title)
    return { id: cid, title: cid === b.chat_session ? t('bots.chat') : s ? s.label || s.title : cid.slice(0, 8) };
  }
  /** a conversation of the workspace by its id: its name as the tree has it (the app's names, never a line's) — the common chat of this
   *  conversation's bot "Main chat"; null — the tree does not have it */
  function convName(cid: string): string | null { if (ownBot && cid === ownBot.chat_session) return t('bots.chat'); const s = (data.project(project)?.sessions ?? []).find(x => x.id === cid); return s ? s.label || s.title || null : null; }
  /** the first turn of a conversation the bot opened (`opened`): from which conversation — its name, when the app has it */
  function openedWords(from: unknown): string { const n = typeof from === 'string' ? threadHere(from)?.title ?? convName(from) : null; return n ? t('rq.ev.opened', { title: n }) : t('rq.ev.openedBare'); }
  /** that conversation, in the section of bots */
  function openThread(cid: string) { const b = ownBot; if (b && liveIds(b).has(cid)) ui.openBot(b.id, cid === b.chat_session ? 'chat' : cid); }
  /** the system's events with words of their own (botRequests.ts) */
  const OWN_EVENT: ReadonlySet<string> = new Set(['request_outcome', 'job', 'opened']);
  const BOT_QUIET: Record<string, string> = { message_worker: 'bots.ev.message', read_worker: 'bots.ev.read', list_workers: 'bots.ev.list', stop_worker: 'bots.ev.stop', remember: 'bots.ev.remember', rewrite_memory: 'bots.ev.rewrite', recall: 'bots.ev.recall', note: 'bots.ev.note',
    list_conversations: 'bots.ev.convList', read_conversation: 'bots.ev.convRead', find_in_conversations: 'bots.ev.convFind', message_conversation: 'bots.ev.convMessage', stop_conversation: 'bots.ev.convStop',
    // the bot removes a copy of the repository it made for its workers — its own line (`copyLine`), in these words
    remove_copy: 'wc.ev.removing' };
  /** A copy the bot's tools name: its branch as the answer gives it, else its name as the answer or the call gives it — one line;
   *  the workspace's word, said as text */
  const copyName = (out: Record<string, any> | null, input: Record<string, any> | null | undefined) => oneLine(out?.branch, 100) || oneLine(out?.copy, 100) || oneLine(input?.copy, 100);
  /** The words of a call of `remove_copy`: removed with its branch, or the branch stays; gone already (the owner removed it);
   *  refused — the refusal opens, as any tool's that failed; still going */
  function copyLine(out: Record<string, any> | null, failed: boolean, done: boolean): string {
    if (failed) return 'wc.ev.notRemoved';
    if (!done || !out) return 'wc.ev.removing';
    return out.removed === true ? (out.branch_deleted === true ? 'wc.ev.removed' : 'wc.ev.removedKeep') : out.gone === true ? 'wc.ev.gone' : 'wc.ev.removing';
  }
  /** the bot's tools about one conversation of the workspace: the one the result names, its title opens it while it is there */
  const CONV_TOOLS = new Set(['read_conversation', 'message_conversation', 'stop_conversation']);
  /** A message that waits in the queue and is not the owner's own words — a bot's event (a worker's, the one before a
   *  compaction) or another bot's message — in the words of its line in the feed, not the fenced text the engine will
   *  read; null — the owner's own, shown as typed and taken back into the draft by a press */
  function queuedNote(q: QueuedItem): string | null {
    const be = q.bot_event;
    // the wake of a wait in the words of its line in the feed
    if (be?.type === 'wait_over') return wakeWords(be, convName);
    // the system's word to go on after the limit
    if (be?.type === 'limit_over') return goOnWords(be);
    // the host's word on a request, a job of the bot due, the first turn of a conversation the bot opened
    if (be?.type === 'request_outcome') return outcomeEventWords(be as Record<string, unknown>).words;
    if (be?.type === 'job') return jobEventWords(be as Record<string, unknown>);
    if (be?.type === 'opened') return openedWords((be as Record<string, unknown>).from);
    if (be) return be.type === 'context_near_full' ? t('bots.ev.ctxFlush', { pct: Math.round(be.pct ?? 0) }) : BOT_EVENT[be.type] ? `${t('bots.ev.worker')} ${be.title || workerTitle(be.worker)} ${workerEventWords(be, qtext(q))}` : t('bots.th.slotEvent');
    if (q.from_bot) return `${t('bots.fromBot', { name: data.bot(q.from_bot.id)?.name ?? q.from_bot.name ?? '' })}: ${withoutBotHead(qtext(q))}`;
    // the owner's answer to a question of the bot: its text is the one for the bot
    const ia = answerMark(q.item_answer);
    if (ia) return t('ask.queued', { no: t('item.no', { n: ia.n }) });
    return null;
  }
  const BOT_EVENT: Record<string, { key: string; icon: string; tone: string }> = { worker_done: { key: 'bots.ev.done', icon: 'check', tone: 'ok' }, worker_waiting: { key: 'bots.ev.waiting', icon: 'alert', tone: 'warn' }, worker_failed: { key: 'bots.ev.failedW', icon: 'alert', tone: 'bad' }, worker_budget: { key: 'bots.ev.budget', icon: 'square', tone: 'warn' },
    // the system tells the bot its context is nearly full — it writes down what matters, then answers
    context_near_full: { key: 'bots.ev.ctxFlush', icon: 'gauge', tone: 'acc' },
    // a worker hit the usage limit of its account — its own line, not "finished" (`workerEventWords`)
    worker_limit: { key: 'wk.limit.bare', icon: 'gauge', tone: 'warn' } };
  /** The words after a worker's name in the line of its event: a limit — what comes of it, by `pool`, and when it resets; a
   *  worker the platform stopped because the owner narrowed the bot's workers (`worker_failed` with `reason: "narrowed"`); a
   *  start its engine refused — by `reason: "refused"`, or a summary of one line "the worker did not start: its engine
   *  refused — …" from an adapter before it (botWorkers.ts `refusalOf`) — the engine's words, as text; else the words of the
   *  kind. `text` — the event's text */
  function workerEventWords(be: { type: string; reason?: string; resets_at?: unknown; pool?: unknown; continues_at?: unknown; stood?: unknown; day_budget?: unknown }, text: string): string {
    // what comes of the worker by the fields of its event — it goes on at the reset, it stands after its continuations, the day
    // budget puts it off; the reasons a worker does not go on, and "Stop everything" — never "ended with an error"
    if (be.type === 'worker_limit') { const w = workerLimitWords(be); if (w) return w; }
    if (be.type === 'worker_failed') { const f = failedWords(be.reason); if (f) return f; }
    if (be.type === 'worker_limit') {
      const r = resetsOf(be.resets_at); const at = r ? whenWords('wk.ev.at', r) : '';
      return be.pool === true ? t('wk.ev.limit', { at }) : be.pool === false ? t('wk.ev.limitNoPool', { at }) : t('wk.limit.bare');
    }
    if (be.type === 'worker_failed' && be.reason === 'narrowed') return t('wk.ev.narrowed');
    if (be.type === 'worker_failed') { const r = refusalOf(be.reason, eventSummary(text)); if (r !== null) return r ? t('wk.ev.refused', { words: r }) : t('wk.ev.refusedBare'); }
    return t(BOT_EVENT[be.type]?.key ?? 'bots.ev.done');
  }
  /** What a held `remember` wanted to write: only the entry as the answer has it, secrets masked (`text`, or `proposal.text`
   *  when the proposal comes as an object) — never the call's own input, which may hold a secret; no text in the answer —
   *  none on the line */
  const heldText = (out: Record<string, any>) => (typeof out.text === 'string' ? out.text : typeof out.proposal?.text === 'string' ? out.proposal.text : '');
  // ---- a bot's tasks (in the code items): the platform's line about what was done to one (`system/bot_item`, written by the
  // adapter in the conversation that did it — the same on every engine), and the calls of the bot's own tools for them, in
  // the app's words. The line comes from the workspace's journal and nobody checked it on the way: its texts are cut to a
  // line here, its link is a link only by the app's own look (`itemLink`), never markup
  const stateWord = (s: unknown) => (isStatus(s) ? t(statusKey(s)) : '');
  const itemFields = (v: unknown) => (Array.isArray(v) ? v : []).map(f => fieldKey(String(f))).filter((k): k is string => !!k).map(k => t(k)).join(', ') || '—';
  /** a line of a wait without a task (no `n`) names no task */
  const bareWait = (d: Record<string, any>) => (d.op === 'wait_set' || d.op === 'wait_over') && typeof d.n !== 'number';
  /** what a line about a task says around the task's title, which stands in quotes between the two parts */
  function itemWords(d: Record<string, any>): [string, string] {
    const st = stateWord(d.status);
    const onItem = typeof d.n === 'number';
    switch (String(d.op)) {
      // a wait: what it waits for and until when — on a task, or without one; why it ended
      case 'wait_set': { const [k, p] = setWords(onItem ? 'wait.feed.setItem' : 'wait.feed.set', d, (id) => workerTitle(id), convName); return around(k, p); }
      // the task moved to a conversation the bot opened — the line stands in both: here, from where; there, to where (the app's names of the
      // conversations)
      case 'moved': { const here = d.to === id; const other = here ? d.from : d.to; const n = typeof other === 'string' ? threadHere(other)?.title ?? convName(other) : null;
        return around(here ? (n ? 'rq.moved.here' : 'rq.moved.hereBare') : n ? 'rq.moved.there' : 'rq.moved.thereBare', { name: n ?? '' }); }
      // (the owner ended it — "The owner has ended the wait")
      case 'wait_over': { if (d.reason === 'owner') return onItem ? around('pz.x.overOwnerItem', {}) : [t('pz.x.overOwner'), '']; const why = whyWords(d.reason, d.worker, (id) => workerTitle(id), { id: d.conversation, ended: d.ended, name: convName }); return onItem ? around(why ? 'wait.overItem' : 'wait.overItemBare', { why }) : [why ? t('wait.over', { why }) : t('wait.overBare'), '']; }
      // a task that waited moved here: its wait came with it (the line names the wait that moved with it — a task that asks and
      // waits too; without the word, a task that waited)
      case 'rehomed': { const [a, b] = around('item.feed.rehomed', {}); const w = typeof d.wait === 'number' && Number.isSafeInteger(d.wait) && d.wait > 0; return [a, `${b}${d.status === 'waiting' || w ? t('wait.feed.movedWith') : ''}`]; }
      case 'made': { const [a, b] = around('item.feed.made', {}); return [a, `${b}${st ? ` → ${st}` : ''}`]; }
      case 'edited': return around('item.feed.edited', { fields: itemFields(d.fields) });
      case 'status': return around('item.feed.status', { from: stateWord(d.from) || '—', to: st || '—' });
      case 'commented': return around('item.feed.commented', { text: lineText(d.text, 200) });
      case 'linked': { const k = d.link?.kind === 'url' || d.link?.kind === 'file' ? d.link.kind : 'worker'; return around(k === 'url' ? 'item.feed.linkedUrl' : k === 'file' ? 'item.feed.linkedFile' : 'item.feed.linkedWorker', {}); }
      case 'closed': { const [a, b] = around(d.by === 'owner' ? 'item.feed.closedOwner' : 'item.feed.closed', { state: st }); return [a, `${b}${d.forced === true ? ` — ${t('item.h.forced')}` : ''}`]; }
      case 'reopened': return around('item.feed.reopened', {});
      // a question to the owner, and the owner's answer: an option's name (the bot's words, the owner chose them) or the
      // owner's own — the line carries 200 characters of either
      case 'asked': return around('item.feed.asked', { text: lineText(d.text, 200) });
      case 'answered': return around('item.feed.answered', { text: lineText(d.text, 200) });
      // the answer did not reach the bot, and the question waits for the owner again: why, when the line says it
      case 'answer_lost': { const k = lostWhyKey(d.why); return around('item.feed.answerLost', { why: k ? `: ${t(k)}` : '' }); }
      default: return around('item.feed.rehomed', {});
    }
  }
  function itemIcon(d: Record<string, any>): string {
    switch (String(d.op)) {
      case 'made': return 'plus'; case 'edited': return 'edit'; case 'status': return 'task'; case 'commented': return 'chat';
      case 'linked': return d.link?.kind === 'url' ? 'ext' : d.link?.kind === 'file' ? 'file' : 'bot';
      case 'closed': return d.status === 'done' ? 'check' : 'x'; case 'reopened': return 'refresh';
      case 'asked': return 'inbox'; case 'answered': return 'send'; case 'answer_lost': return 'alert'; case 'wait_set': return 'calendar'; case 'wait_over': return 'refresh'; case 'moved': return 'arrowUR'; default: return 'home';
    }
  }
  /** The bot of this conversation: a line about one of its tasks opens the task's card when the line names the epoch of the
   *  store the app's copy has — the number is that task's then; a line without the epoch, or with another, only tells */
  const ownBot = $derived(data.botOf(info));
  /** the bot whose workers stand in a line over this field (WorkersDock.svelte): this is one of its living chats — the main one or one
   *  open next to it; a worker's chat and a chat the bot left have none (everything is read before the conditions: Svelte 5.57) */
  const dockBot = $derived.by(() => { const b = ownBot; const kind = info?.bot?.kind; const here = id; return b && kind === 'chat' && liveIds(b).has(here) ? b : null; });
  // what the bot's feed says of its copies of the repository: the latest answers of `start_worker`, `read_worker` and
  // `list_workers` about each, kept for the panel and the worker's strip (botCopies.ts) — a bot's conversation only (everything is
  // read before the conditions: Svelte 5.57 keeps what an effect's last run read)
  $effect(() => { const b = ownBot; const kind = info?.bot?.kind; const evs = events; if (!b || kind !== 'chat') return; const told = copiesTold(evs); untrack(() => data.noteCopies(b.id, told)); });
  // …and of its workers' going on after the limit or the pause (botPause.ts `workersTold`) — for their facts
  $effect(() => { const b = ownBot; const kind = info?.bot?.kind; const evs = events; if (!b || kind !== 'chat') return; const told = workersTold(evs); untrack(() => data.noteWorkersSaid(b.id, told)); });
  function lineItem(d: Record<string, any>): { it: Item; epoch: string } | null {
    const b = ownBot; const c = b ? data.botItems[b.id] : null;
    if (!c?.supported || !c.epoch || typeof d.epoch !== 'string' || d.epoch !== c.epoch) return null;
    const it = [...c.items, ...c.closed].find(x => x.n === d.n);
    return it ? { it, epoch: c.epoch } : null;
  }
  // ---- the owner's answer as its message carries it to the bot (`item_answer`): told as an answer to the task's question,
  // never as the text for the bot with its fence. The mark says what to show: the task's title, the question, the option's
  // name, the owner's own words. A mark of an older agent has none of them: then the text for the bot is read — the adapter
  // puts it together one way (agentd botitems.rs `answer_message`): the task and the question in the fence, then the option
  // the owner chose or the owner's own words —, and what it does not give, the platform's lines about the question in this
  // feed do
  /** the platform's lines about each question of this feed, by its id: the question asked, the answer given */
  const askLines = $derived.by(() => {
    const m = new Map<number, { asked?: Record<string, any>; answered?: Record<string, any> }>();
    for (const e of events) {
      if (e.kind !== 'system' || (e as any).subtype !== 'bot_item') continue;
      const d = (e.data ?? {}) as Record<string, any>; const op = d.op;
      if ((op === 'asked' || op === 'answered') && typeof d.ask === 'number') m.set(d.ask, { ...(m.get(d.ask) ?? {}), [op]: d });
    }
    return m;
  });
  /** the first message of each `qid`: the same message once more is the workspace's agentd giving it again after a restart */
  const firstQid = $derived.by(() => { const m = new Map<string, number>(); for (const e of events) if (e.kind === 'user' && typeof e.qid === 'string' && !m.has(e.qid)) m.set(e.qid, e.seq); return m; });
  function answerOf(e: SessionEvent, ia: AnswerMark): { again: boolean; title: string; question: string; label: string; words: string } {
    const text = userText(e); const close = text.indexOf('\n>>>\n');
    const head = close >= 0 ? text.slice(0, close) : ''; const tail = close >= 0 ? text.slice(close + 5) : '';
    const l = askLines.get(ia.ask);
    const OWN = "The owner's answer:\n";
    const first = typeof e.qid === 'string' ? firstQid.get(e.qid) : undefined;
    return {
      again: first !== undefined && first < e.seq,
      title: ia.title ?? lineText(/^item \d+: (.*)$/m.exec(head)?.[1] ?? l?.answered?.title ?? l?.asked?.title, 120),
      question: ia.question ?? lineText(/^your question: (.*)$/m.exec(head)?.[1] ?? l?.asked?.text, 300),
      label: ia.option != null ? ia.label ?? lineText(/^The owner chose option \d+ of the ones you offered: (.*)$/m.exec(tail)?.[1] ?? l?.answered?.text, 80) : '',
      words: ia.option == null ? ia.words ?? noteText(tail.startsWith(OWN) ? tail.slice(OWN.length) : l?.answered?.text, 2000) : '',
    };
  }
  /** the bot's calls of its tools for tasks, in its words; a write that went is told by the platform's own line about the
   *  task (above), so its call draws nothing — only one that failed, or that changed nothing */
  const ITEM_TOOL_WORD: Record<string, string> = { add_item: 'item.tool.add', update_item: 'item.tool.update', close_item: 'item.tool.close', list_items: 'item.tool.list', show_item: 'item.tool.show' };
  /** a call of ask_owner that asked nothing (refused, or the question was asked already): the task it was about, as the
   *  other lines of the tasks name it — never "asked you about № 4" */
  const askToolWords = (failed: boolean, no: string) => t(failed ? (no ? 'item.tool.askFailed' : 'item.tool.askFailedNone') : no ? 'item.tool.askAlready' : 'item.tool.askAlreadyNone', { no });
  /** a task's number as the bot gave it in a call (a number, or a string of digits, `#3` too) */
  const itemNo = (v: unknown) => { const m = /^#?(\d{1,9})$/.exec(String(v ?? '').trim()); return m ? t('item.no', { n: Number(m[1]) }) : ''; };
</script>

{#snippet botToolLine(b: any)}
  {@const name = botTool(b.name) ?? ''}
  {@const res = toolResults[b.id]}
  {@const out = toolJson(res?.text)}
  {#if name === 'start_worker'}
    {@const wid = typeof out?.worker === 'string' ? out.worker : ''}
    {@const title = String(b.input?.title ?? out?.title ?? '')}
    <!-- the engine the worker started on, as the answer names it: "Started a worker… · Codex" -->
    {@const eng = engineNamed(out?.engine)}
    <!-- the copy it started in: "… · in a new copy bot/pilot/…", "… · in the copy …"; here — nothing -->
    {@const cp = out?.copy && typeof out.copy === 'object' ? copyName(out.copy, null) : ''}
    {@const cw = cp ? around(out!.copy.new === true ? 'wc.ev.new' : 'wc.in', {}) : null}
    {#if res?.error}
      <details class="m bot-event bad" data-tool={name}><summary><Icon name="alert" size="s" /><span>{t('bots.ev.startFailed')} <b class="mono">{title}</b></span></summary><div class="ev-text">{res.text}</div></details>
    {:else}
      <div class="m bot-event start" data-tool={name}><Icon name="play" size="s" /><span>{res ? t('bots.ev.started') : t('bots.ev.starting')}{' '}{#if wid}<button class="w-link mono" title={t('bots.ev.open')} onclick={() => openWorker(wid)}>{title || wid.slice(0, 8)}</button>{:else}<b class="mono">{title}</b>{/if}{#if eng}<span data-started-engine={eng}>{' · '}{engineTitle(eng)}</span>{/if}{#if cw}<span data-started-copy={out!.copy.new === true ? 'new' : 'existing'}>{' · '}{cw[0]}<b class="mono">{cp}</b>{cw[1]}</span>{/if}</span>{#if !res && working}<span class="spin"></span>{/if}</div>
    {/if}
  {:else if name === 'remove_copy'}
    <!-- the bot removes a copy it made: what came of it in the app's words; a refusal opens with the platform's words -->
    {@const cn = copyName(out, b.input)}
    {@const cw = around(copyLine(out, !!res?.error, !!res), {})}
    {#if res?.error}
      <details class="m bot-event quiet bad" data-tool={name}><summary><Icon name="alert" size="s" /><span>{cw[0]}<b class="mono">{cn}</b>{cw[1]}</span></summary><div class="ev-text">{res.text}</div></details>
    {:else}
      <div class="m bot-event quiet" data-tool={name} data-copy-removed={out?.removed === true ? (out.branch_deleted === true ? 'branch' : 'copy') : out?.gone === true ? 'gone' : undefined}><Icon name="trash" size="s" /><span>{cw[0]}<b class="mono">{cn}</b>{cw[1]}</span>{#if !res && working}<span class="spin"></span>{/if}</div>
    {/if}
  {:else if ITEM_TOOLS.has(name)}
    <!-- a call of the tools for the bot's tasks: a look at them is a quiet line; a write that went draws nothing — the
         platform's line about the task says what was done; one that failed or changed nothing is a line of its own -->
    {@const looking = name === 'list_items' || name === 'show_item'}
    {@const what = name === 'add_item' ? lineText(b.input?.title, 120) : name === 'list_items' ? '' : itemNo(b.input?.item)}
    {@const named = name === 'add_item' && what ? `«${what}»` : what}
    {@const nothing = out?.already === true ? t('item.tool.already') : out?.unchanged === true ? t('item.tool.unchanged') : ''}
    {#if res?.error}
      <details class="m bot-event quiet bad" data-tool={name}><summary><Icon name="alert" size="s" /><span>{#if name === 'ask_owner'}{askToolWords(true, named)}{:else}{t(ITEM_TOOL_WORD[name])}{#if named}{' '}<b>{named}</b>{/if} · {t('bots.ev.failed')}{/if}</span></summary><div class="ev-text">{res.text}</div></details>
    {:else if looking || nothing}
      <div class="m bot-event quiet" data-tool={name}><Icon name="task" size="s" /><span>{#if name === 'ask_owner'}{askToolWords(false, named)}{:else}{t(ITEM_TOOL_WORD[name])}{#if named}{' '}<b>{named}</b>{/if}{#if nothing}{' · '}{nothing}{/if}{/if}</span>{#if !res && working}<span class="spin"></span>{/if}</div>
    {/if}
  {:else if reqOn && REQ_TOOLS.has(name)}
    <!-- a call of the tools of the requests that went draws nothing — the request's own line says what was asked and what came of it; one
         refused before anything was written is a line of its own, its words open; a look at the bot's jobs is a quiet line. A service
         without `bot_requests` (one rolled back) draws no line of a request: its calls are the lines of a tool, as before -->
    {#if res?.error}<details class="m bot-event quiet bad" data-tool={name}><summary><Icon name="alert" size="s" /><span>{t(`rq.tool.${name}`)} · {t('bots.ev.failed')}</span></summary><div class="ev-text">{res.text}</div></details>
    {:else if name === 'list_jobs'}<div class="m bot-event quiet" data-tool={name}><Icon name="calendar" size="s" /><span>{t('rq.tool.looked')}</span>{#if !res && working}<span class="spin"></span>{/if}</div>{/if}
  {:else if out?.held === true}
    <!-- the screening held the entry — it waits for the owner as a card on the panel; the line carries its text, so that
         several such lines are told apart -->
    {@const what = heldText(out)}
    <div class="m bot-event quiet held" data-tool={name} data-held={String(out.reason ?? '')}><Icon name="alert" size="s" /><span>{t('bots.ev.held')}{#if what}{' · '}<span class="q">«{what.length > 160 ? what.slice(0, 160) + '…' : what}»</span>{/if}</span></div>
  {:else}
    {@const quoted = name === 'remember' || name === 'note' || name === 'find_in_conversations'}
    {@const ca = CONV_TOOLS.has(name) && !res?.error ? convAnswered(out) : null}
    <!-- a conversation tool that failed shows what the bot asked for, as it asked; one that answered — the conversation the
         answer names; one still running — only its words -->
    <!-- a note is shown as the adapter kept it — the answer's `text`, secrets masked — never as the call gave it; no text
         in the answer (an adapter before it, a note that was refused) — the line without a quote -->
    {@const what = name === 'note' ? (typeof out?.text === 'string' ? out.text : '') : quoted ? String(b.input?.text ?? '') : name === 'message_worker' || name === 'read_worker' || name === 'stop_worker' ? workerTitle(b.input?.worker) : CONV_TOOLS.has(name) ? (res?.error ? String(b.input?.conversation ?? '').slice(0, 8) : ca?.title ?? '') : ''}
    {#if res?.error}
      <details class="m bot-event quiet bad" data-tool={name}><summary><Icon name="alert" size="s" /><span>{BOT_QUIET[name] ? t(BOT_QUIET[name]) : t('bots.ev.tool', { name })}{#if what}{' '}<b class={name === 'remember' || name === 'note' ? '' : 'mono'}>{what}</b>{/if} · {t('bots.ev.failed')}</span></summary><div class="ev-text">{res.text}</div></details>
    {:else}
      <div class="m bot-event quiet" data-tool={name}><Icon name={name === 'remember' || name === 'rewrite_memory' || name === 'recall' || name === 'note' ? 'book' : 'bot'} size="s" /><span>{BOT_QUIET[name] ? t(BOT_QUIET[name]) : t('bots.ev.tool', { name })}{#if what}{' '}{#if quoted}<span class="q">«{what.length > 160 ? what.slice(0, 160) + '…' : what}»</span>{:else if ca}{#if ca.known}<button class="w-link conv" title={t('bots.ev.convOpen')} onclick={() => openConv(ca.id)}>«{what}»</button>{:else}<b>«{what}»</b>{/if}{:else}<button class="w-link mono" title={t('bots.ev.open')} onclick={() => openWorker(b.input?.worker)}>{what}</button>{/if}{/if}{#if name === 'stop_worker' && out && 'continues_at' in out && out.continues_at === null}<span data-called-off>{' · '}{t('pz.t.calledOff')}</span>{/if}</span>{#if !res && working}<span class="spin"></span>{/if}</div>
    {/if}
  {/if}
{/snippet}

<!-- a conversation by voice in the feed: how long, how much was asked in it; it folds what was said, which stands after it as messages -->
{#snippet talkRow(g: TalkGroup)}
  {@const says = [g.live ? t('talk.row.live') : t('talk.row'), g.secs === null ? '' : g.secs < 60 ? t('talk.row.sec', { n: g.secs }) : t('talk.row.min', { n: Math.round(g.secs / 60) }), g.asked ? t('talk.row.asked', { n: g.asked }) : '', g.cost ? money(g.cost) : '', !g.live && !g.lines.length ? t('talk.row.none') : ''].filter(Boolean).join(' · ')}
  {#if g.lines.length}<button class="m sys talk-fold" data-talk-row={g.live ? 'live' : 'over'} data-seq={g.seq} aria-expanded={!foldedTalks.has(g.seq)} title={t(foldedTalks.has(g.seq) ? 'talk.row.show' : 'talk.row.hide')} onclick={() => foldTalk(g.seq)}><Icon name="talk" size="s" /><span>{says}</span><Icon name="chevD" size="s" /></button>
  {:else}<div class="m sys talk-fold" data-talk-row={g.live ? 'live' : 'over'} data-seq={g.seq}><Icon name="talk" size="s" /><span>{says}</span></div>{/if}
{/snippet}
<!-- a line of it: on the side of whoever said it, as the messages are; one being said grows word by word. What the voice says is formatted, as the agent's
     answers are — but for what a command said in plain words would lose by it (`literal`: "ls -d */", "<dir>") -->
{#snippet talkLine(l: TalkLine)}
  {@const words = seen(l, talkHere ? talk.telling : null)}
  {@const being = l.seq < 0 || words.length < l.text.length}
  <div class="m said {l.who === 'owner' ? 'user' : 'agent'}" class:wide={l.who === 'voice' && l.text.includes('```')} data-talk-who={l.who} data-being-said={being ? '' : undefined} data-seq={l.seq > 0 ? l.seq : undefined}><div class="txt">{#if l.who === 'voice'}<Answer text={forEyes(words)} at={here} tiles={false} literal live={being}>{#snippet around(said)}{@render said()}{/snippet}</Answer>{:else}{words}{/if}{#if being}<span class="caret"></span>{/if}</div>{#if l.who === 'voice' && !being && inOneRow(l.text)}<div class="one-row">{t('talk.oneRow')}</div>{/if}<span class="said-aloud"><Icon name={l.who === 'owner' ? 'talk' : 'volume'} size="s" />{l.who === 'owner' ? '' : `${t('talk.who.voice', voiceOf(l.agent ?? info?.agent, l.agent === 'live' ? l.name || t('tl.agent') : null))} · `}{t('talk.aloud')}{l.agent === 'live' ? ` · ${fmt.time(new Date(l.at))}` : ''}</span></div>
{/snippet}
{#snippet fromBot(fb: { id?: string; name?: string })}
  <!-- a bot's message in a conversation it did not start: its portrait and name, as in the tree of workspaces; a bot
       removed since — the name it had, a neutral picture -->
  {@const b = data.bot(fb.id)}
  {@const gone = !b && data.botsLoaded}
  {@const name = b?.name || fb.name || ''}
  <div class="sk xs from-bot-head" title={t('bots.fromBot', { name })}><BotAvatar avatar={b?.avatar} size={18} /><b>{name}</b><span class="muted">· {gone ? t('bots.fromBotGone') : t('bots.fromBotTag')}</span></div>
{/snippet}

{#snippet itemLine(e: SessionEvent)}
  <!-- what was done to a bot's task: who did it in the words of the line, the task's title in quotes, its state; a worker
       linked opens its conversation, an address linked is a link only when it is http(s) -->
  {@const d = (e.data ?? {}) as Record<string, any>}
  {@const op = String(d.op)}
  {@const w = itemWords(d)}
  {@const lk = op === 'linked' ? itemLink(d.link) : null}
  {@const raw = op === 'linked' && !lk ? lineText(d.link?.ref ?? d.text, 300) : ''}
  <!-- a close's note, and what a wait waits for in the bot's words: text, in quotes -->
  {@const note = op === 'closed' || op === 'wait_set' ? lineText(d.text, 200) : ''}
  {@const li = lineItem(d)}
  <div class="m bot-event quiet item-ev" class:done={op === 'closed' && d.status === 'done'} class:asked={op === 'asked' || op === 'answer_lost'} data-seq={e.seq} data-item-op={op} data-by={String(d.by ?? '')} data-reason={op === 'wait_over' ? String(d.reason ?? '') : undefined}>
    <Icon name={itemIcon(d)} size="s" />
    <span>{w[0]}{#if bareWait(d)}{:else if li}<button class="w-link it-t" data-item-open={li.it.n} title={t('item.openCard')} onclick={() => ui.openItem(ownBot!, li.it, li.epoch)}>«{lineText(d.title, 120)}»</button>{:else}<b class="it-t">«{lineText(d.title, 120)}»</b>{/if}{w[1]}{#if lk}{' '}{#if lk.kind === 'worker'}{#if workerOf(lk.ref)}<button class="w-link mono" title={t('bots.ev.open')} onclick={() => openWorker(lk.ref)}>{workerTitle(lk.ref, lk.title ?? '')}</button>{:else}<b class="mono">{lk.title ?? lk.ref.slice(0, 8)}</b>{/if}{:else if lk.kind === 'url'}<a class="ext" href={lk.ref} target="_blank" rel="noopener noreferrer" data-feed-url>{lk.title ?? lk.ref}</a>{#if lk.title}{' '}<span class="addr mono">{lk.ref}</span>{/if}{:else}<span class="mono" data-feed-file>{lk.ref}</span>{/if}{:else if raw}{' '}<span class="mono" data-feed-raw>{raw}</span>{/if}{#if note}{' — '}<span class="q">«{note}»</span>{/if}</span>
  </div>
{/snippet}

{#snippet requestLine(e: SessionEvent)}
  <!-- a request of the bot to the host: what it asked, and the host's word — one line a request; the bot's text is plain text in a line of
       its own, cut with an ellipsis, whole when the line is opened; the conversation the host opened is a link only when the app has it
       among the bot's conversations -->
  {@const p = reqPairs.lines.get(e.seq) as ReqPair}
  {@const d = p.asked ?? p.outcome ?? {}}
  {@const kind = kindOf(d.kind)}
  {@const said = outcomeSaid(p, now)}
  {@const text = lineText(p.asked?.text, 300)}
  {@const th = kind === 'thread_open' && said.state === 'done' ? openedOf(p.outcome) : null}
  {@const moved = th ? movedWords(p.outcome?.moved) : ''}
  <!-- the name the bot gave in its `asked` — the conversation's title, the job's name — after what it asked, plain text in one line cut with an
       ellipsis; the conversation opened is named by the outcome (a link), not twice -->
  {@const named = th ? '' : kind === 'thread_open' ? lineText(p.asked?.title, 80) : kind === 'job_set' || kind === 'job_cancel' ? lineText(p.asked?.name, 80) : ''}
  {#snippet head()}<Icon name={reqIcon(d.kind)} size="s" /><span class="rq-head"><span data-req-words>{askWords(d.kind)}</span>{#if named}{' '}<span class="rq-name" data-req-name title={named}>«{named}»</span>{/if}{' — '}<span class="rq-out" data-req-outcome>{said.words}</span>{#if th}{@const known = threadHere(th.id)}{' '}{#if known}<button class="w-link conv" data-req-thread={th.id} title={t('bots.ev.convOpen')} onclick={(ev) => { ev.preventDefault(); openThread(th.id); }}>«{known.title}»</button>{:else}<b data-req-thread-text>«{th.title || th.id.slice(0, 8)}»</b>{/if}{/if}{#if moved}{'; '}<span data-req-moved>{moved}</span>{/if}</span>{#if text}<span class="rq-t" data-req-text>«{text}»</span>{/if}{/snippet}
  {#if text}<details class="m bot-event quiet req-ev {said.tone}" data-seq={e.seq} data-req-kind={kind ?? 'other'} data-req-state={said.state}><summary>{@render head()}</summary><div class="ev-text rq-full" data-req-full>{text}</div></details>
  {:else}<div class="m bot-event quiet req-ev {said.tone}" data-seq={e.seq} data-req-kind={kind ?? 'other'} data-req-state={said.state}>{@render head()}</div>{/if}
{/snippet}

<!-- what the owner has replied to in a messenger, or has forwarded there: somebody's words, as such -->
{#snippet talkPart(p: TalkPart)}<blockquote class="talk-part" data-talk-part={p.kind}><span class="xs">{p.kind === 'quote' ? t('msgr.quote') : p.kind === 'missing' ? t('msgr.missing') : p.from ? t('msgr.fwdOf', { from: p.from }) : t('msgr.fwd')}</span>{p.text}</blockquote>{/snippet}
{#snippet answerLine(e: SessionEvent, ia: AnswerMark)}
  <!-- the owner's answer to a question of the bot: which task, the question, the option or the words — not the text for the
       bot; the same message once more (a restart of agentd) is a quiet line, not a second answer -->
  {@const a = answerOf(e, ia)}
  {#if a.again}
    <div class="m sys muted item-answer-again" data-seq={e.seq} data-item-answer-again={ia.n}><Icon name="refresh" size="s" /> {t('ask.feedAgain', { no: t('item.no', { n: ia.n }) })}</div>
  {:else}
    <div class="m user item-answer" data-seq={e.seq} data-item-answer={ia.n} data-ask={ia.ask}>
      <div class="sk xs"><Icon name="task" size="s" /><span>{t('ask.feedHead', { no: t('item.no', { n: ia.n }) })}{#if a.title}{' '}<b>«{a.title}»</b>{/if}</span></div>
      {#if a.question}<div class="ia-q" data-answer-question>{a.question}</div>{/if}
      {#if ia.option != null}<div class="txt" data-answer-option={ia.option}>{t('ask.feedOption', { k: ia.option + 1 })}{#if a.label}{': '}«{a.label}»{/if}</div>
      {:else if a.words}<div class="txt" data-answer-words>{a.words}</div>
      {:else}<div class="txt" data-answer-words>{t('ask.feedWords')}</div>{/if}
    </div>
  {/if}
{/snippet}

{#snippet platformNote(e: SessionEvent)}
  <!-- what the platform added for the bot at the end of this message: folded, as it is, monospace, no markup -->
  {@const tx = noteText(e.note)}
  {#if tx}<details class="m pnote" data-note-of={e.seq}><summary><Icon name="info" size="s" /> {t('ask.note')}</summary><pre class="mono">{tx}</pre></details>{/if}
{/snippet}

{#snippet botEventLine(e: SessionEvent)}
  {@const be = e.bot_event as { type: string; worker?: string; title?: string; pct?: number; reason?: string; item?: number; resets_at?: unknown; pool?: unknown; continues_at?: unknown; stood?: unknown; day_budget?: unknown; n?: unknown; held?: unknown }}
  {#if be.type === 'limit_over'}
    <!-- the system's word to go on after the usage limit: a line of its own, never a worker's "finished"; opened, what the bot was
         told — as text -->
    {@const gt = eventSummary(userText(e))}
    <details class="m bot-event ev goon" data-seq={e.seq} data-event="limit_over">
      <summary><Icon name="refresh" size="s" /><span>{goOnWords(be)}</span></summary>
      {#if gt}<div class="ev-text" data-goon-text>{gt}</div>{/if}
    </details>
  {:else if be.type === 'wait_over'}
    <!-- the wake of a wait: the system's event, not the owner's words and no worker's — what ended the wait, and the task by
         number; opened, what the bot was told — as text: it carries the bot's own note and a task's title -->
    {@const wt = eventSummary(userText(e))}
    <details class="m bot-event ev wake" data-seq={e.seq} data-event="wait_over" data-reason={String(be.reason ?? '')}>
      <summary><Icon name="refresh" size="s" /><span>{wakeWords(be, convName)}</span></summary>
      {#if wt}<div class="ev-text" data-wake-text>{wt}</div>{/if}
    </details>
  {:else if be.type === 'room'}
    <!-- a turn of the bot in a room of the bots — whose word it answers, the owner's or a colleague's request, or his own: a job he has set there is due; opened, what the bot has read, as text -->
    {@const by = (be as { by?: unknown }).by}
    {@const due = typeof by === 'string' && by === info?.bot?.id}
    {@const rt = roomRead(userText(e))}
    <details class="m bot-event ev sys-ev" data-seq={e.seq} data-event="room" data-by={by === 'owner' ? 'owner' : due ? 'clock' : 'bot'}>
      <summary><Icon name="room" size="s" /><span>{by === 'owner' ? t('rm.ev.owner') : due ? t('rm.ev.clock') : t('rm.ev.ask', { bot: (typeof by === 'string' && data.bot(by)?.name) || t('rm.add.bot').toLowerCase() })}</span></summary>
      {#if rt}<div class="ev-text rq-full" data-event-text>{rt}</div>{/if}
      {#each (e.content ?? []).filter((b: any) => b.type === 'image') as b, i (i)}<div class="muted sm">📷 {t('agents.image')}{b.bytes ? ` · ${Math.round(b.bytes / 1024)} KB` : ''}</div>{/each}
    </details>
  {:else if be.type === 'request_outcome' || be.type === 'job' || be.type === 'opened' || !BOT_EVENT[be.type]}
    <!-- the system's events about the bot's requests — the host's word on one, a job of the bot due, the first turn of a
         conversation the bot opened, with its note —, and any event this app does not know: a line of its own, never a worker's
         "finished" and never the owner's word; opened, what the bot was told, as plain text -->
    {@const bx = e.bot_event as Record<string, unknown>}
    {@const st = be.type === 'request_outcome' ? outcomeEventWords(bx) : null}
    {@const from = be.type === 'opened' && typeof bx.from === 'string' ? threadHere(bx.from) : null}
    {@const tx = eventSummary(userText(e))}
    <details class="m bot-event ev sys-ev {st?.tone ?? ''}" data-seq={e.seq} data-event={OWN_EVENT.has(be.type) ? be.type : 'other'} data-event-type={be.type} data-req-state={st?.state}>
      <summary><Icon name={be.type === 'request_outcome' ? reqIcon(bx.kind) : be.type === 'job' ? 'calendar' : be.type === 'opened' ? 'bot' : 'info'} size="s" /><span>{#if st}{st.words}{:else if be.type === 'job'}{jobEventWords(bx)}{:else if from}{@const w = around('rq.ev.opened', {})}{w[0]}<button class="w-link conv" data-opened-from={from.id} title={t('bots.ev.convOpen')} onclick={(ev) => { ev.preventDefault(); openThread(from.id); }}>{from.title}</button>{w[1]}{:else if be.type === 'opened'}{openedWords(bx.from)}{:else}{t('rq.ev.other')}{/if}</span></summary>
      {#if tx}<div class="ev-text rq-full" data-event-text>{tx}</div>{/if}
    </details>
  {:else}
  {@const kind = BOT_EVENT[be.type] ?? { key: 'bots.ev.done', icon: 'bot', tone: '' }}
  {@const text = be.type === 'context_near_full' ? dedent(eventSummary(userText(e))) : eventSummary(userText(e))}
  <!-- a start the engine refused: its words are in the line, as text; the event's text opens as any event's does — never
       hidden -->
  {@const refused = be.type === 'worker_failed' && refusalOf(be.reason, text) !== null}
  <!-- (a worker that does not go on by itself, and one "Stop everything" stopped, are no failure of the worker) -->
  {@const why = be.type === 'worker_failed' && typeof be.reason === 'string' && FAILED_WHY.has(be.reason) ? be.reason : null}
  <details class="m bot-event ev {why ? 'warn' : kind.tone}" data-seq={e.seq} data-event={be.type} data-reason={be.type === 'worker_failed' ? (be.reason === 'narrowed' ? 'narrowed' : why ?? (refused ? 'refused' : undefined)) : undefined} data-goes-on={be.type === 'worker_limit' && workerLimitWords(be) ? (be.stood === true ? 'stood' : be.held === 'host_limit' ? 'spend' : be.day_budget === true ? 'day' : 'at') : undefined}>
    <!-- the system's own event: the context is nearly full — the bot writes down what matters; opened, it shows what the
         bot was told, as a worker's event shows what the worker said -->
    {#if be.type === 'context_near_full'}<summary><Icon name={kind.icon} size="s" /><span>{t(kind.key, { pct: Math.round(be.pct ?? 0) })}</span></summary>
    {:else}<summary><Icon name={kind.icon} size="s" /><span>{t('bots.ev.worker')}{' '}<button class="w-link mono" title={t('bots.ev.open')} onclick={(ev) => { ev.preventDefault(); openWorker(be.worker); }}>{be.title || workerTitle(be.worker)}</button>{' '}<span data-event-words>{workerEventWords(be, userText(e))}</span></span></summary>{/if}
    {#if text}<Answer {text} at={placeOf(be.worker)}>{#snippet around(words)}<div class="ev-text">{@render words()}</div>{/snippet}</Answer>{/if}
  </details>
  {/if}
{/snippet}

<!-- the agent's request: a card of the feed; on the lower half of a tabletop at the top of the composer, under the fold -->
{#snippet permCard(e: any)}
  <div class="m perm" data-request={e.request_id} class:done={pendingIds.has(e.request_id)} class:else={elsewhere.has(e.request_id)}>
    {#if e.question}
      <div class="ph">❓ {t('agents.question')}</div>
      {#each e.input?.questions ?? [] as q}
        <div class="q"><b>{q.header ? q.header + ': ' : ''}</b>{q.question}</div>
        {#if !pendingIds.has(e.request_id)}
          <div class="opts">{#each q.options ?? [] as o}<button class="mini" disabled={draftState.permissionPending[e.request_id]} aria-pressed={(picks[e.request_id]?.[q.question] ?? []).includes(o.label)} class:active={(picks[e.request_id]?.[q.question] ?? []).includes(o.label)} title={o.description} onclick={() => pick(e.request_id, q.question, o.label, !!q.multiSelect)}>{o.label}</button>{/each}</div>
          <input class="own" disabled={draftState.permissionPending[e.request_id]} aria-label={t('ux.answerField', { question: q.question })} placeholder={t('agents.ownAnswer')} value={custom[e.request_id]?.[q.question] ?? ''} oninput={(ev) => { custom[e.request_id] = { ...(custom[e.request_id] ?? {}), [q.question]: (ev.target as HTMLInputElement).value }; }} />
        {/if}
      {/each}
      {#if !pendingIds.has(e.request_id)}<div class="row pacts"><button class="primary mini" disabled={draftState.permissionPending[e.request_id] || !canAnswer(e)} onclick={() => submitAnswers(e)}>{t('agents.answer')}</button><button class="mini" disabled={draftState.permissionPending[e.request_id]} onclick={() => answer(e, 'deny', { message: t('inbox.declined') })}>{t('agents.skip')}</button></div>{/if}
    {:else}
      <div class="ph"><Icon name="shield" size="s" /> {#if planOf(e)}<b>{t('plan.title')}</b>{:else}{t('agents.permission')}: <b>{e.tool_name}</b>{/if}{#if ruleOf(e)}<span class="chip mono rule" title={t('perm.rule')}>{ruleOf(e)}</span>{/if}</div>
      {#if e.title || e.description}<div class="muted">{e.title ?? ''} {e.description ?? ''}</div>{/if}
      {#if planOf(e)}<PlanText text={planOf(e)} />{:else}<pre class="mono">{changeOf(e) || adapterAt(e.seq).toolSummary(e.tool_name, e.input) || JSON.stringify(e.input, null, 1)}</pre>{/if}
      {#if e.decision_reason}<div class="muted sm">{e.decision_reason}</div>{/if}
      {#if !pendingIds.has(e.request_id)}
        <div class="row pacts">
          <button class="primary mini" disabled={draftState.permissionPending[e.request_id]} onclick={() => answer(e, 'allow')}>{t('agents.allow')}</button>
          {#if ruleOf(e)}<button class="mini" disabled={draftState.permissionPending[e.request_id]} onclick={(ev) => { ev.stopPropagation(); rememberMenu(ev.currentTarget as HTMLElement, e); }}>{t('perm.remember')} ▾</button>{:else if e.provider !== 'acp' || (e.options ?? []).some((o: any) => o.kind === 'allow_always')}<button class="mini" disabled={draftState.permissionPending[e.request_id]} onclick={() => answer(e, 'allow', { remember: true })}>{t('agents.allowAlways')}</button>{/if}
          <button class="mini danger" disabled={draftState.permissionPending[e.request_id]} onclick={() => answer(e, 'deny')}>{t('agents.deny')}</button>
        </div>
      {/if}
    {/if}
    {#if elsewhere.has(e.request_id)}{@const x = elsewhere.get(e.request_id)!}<div class="elsewhere" class:no={x.behavior !== 'allow'} data-elsewhere={x.behavior}><Icon name={x.behavior === 'allow' ? 'checkc' : 'x'} size="s" /><span>{elseWords(x)} · {when(Math.floor(x.ts / 1000))}</span></div>
    {:else if draftState.permissionErrors[e.request_id]}<div class="err" role="alert">{draftState.permissionErrors[e.request_id]}</div>{/if}
  </div>
{/snippet}

<!-- the engine's own words: why a turn failed — in the colour of an error; a model or an effort it did not take, its talk begun anew, a turn a usage limit cut
     (the note next to it says what comes of that) — quiet. A long one is cut, and the rest opens in place: a phone has no hover -->
{#snippet engineLine(e: SessionEvent)}
  {@const said = String(e.data?.message ?? '').trim()}
  {@const n = cutAt(said)}
  {@const bad = e.data?.turn === true && e.data?.limit !== true}
  {#snippet sign()}{#if bad}⚠️{:else}<Icon name={e.subtype === 'thread_restarted' ? 'refresh' : 'info'} size="s" />{/if}{/snippet}
  {#if n < said.length}<details class="m sys engine" class:bad class:muted={!bad} data-engine={e.subtype} data-seq={e.seq}><summary>{@render sign()} {said.slice(0, n)}<span class="more">… {t('turn.more')}</span></summary>{said.slice(n).trim()}</details>
  {:else if said}<div class="m sys engine" class:bad class:muted={!bad} data-engine={e.subtype} data-seq={e.seq}>{@render sign()} <span>{said}</span></div>{/if}
{/snippet}

<!-- the chat went from one engine to another, and what its new one may do there; what an engine was given of the chat — opened, exactly that text -->
{#snippet movedLine(m: Moved, ts: number)}
  {@const bot = m.only ? data.botOf(info) : null}
  <div class="m sys eng-moved" data-seq={m.seq} data-engine-moved={m.to.agent} title={bot ? t('eng.onlyHereHint', { bot: bot.name, engine: engineTitle(bot.agent || 'claude') }) : undefined}><span class="em">{#each [m.from, m.to] as x, i (i)}{#if i}{' '}<span aria-hidden="true">→</span>{' '}{/if}<span class="side"><Icon name={adapterFor(x.agent).icon} size="s" /> {engineTitle(x.agent)}{x.model ? ` · ${shortModel(x.model)}` : ''}</span>{/each}{' '}<span class="muted">{[when(Math.floor(ts / 1000)), m.only ? t('eng.onlyHere') : '', m.stopped ? t('eng.stopped', { n: m.stopped }) : ''].filter(Boolean).join(' · ')}</span></span></div>
  {#if m.mode}<div class="m sys muted" data-engine-mode={m.mode}><Icon name="shield" size="s" /> {adapterFor(m.to.agent).modeLabel(m.mode, m.seq === eraSeq ? caps : null)}</div>{/if}
{/snippet}

{#snippet recapLine(seq: number, ts: number, r: { agent: string; chars: number; max: number; part: boolean })}
  {@const got = recaps[seq]?.ts === ts ? recaps[seq] : undefined}
  <details class="m pnote eng-recap" data-recap={seq} ontoggle={(ev) => { if ((ev.currentTarget as HTMLDetailsElement).open) void readRecap(seq, ts); }}><summary><Icon name="info" size="s" /> <span>{t(r.part ? 'eng.recapPart' : 'eng.recapGot', { engine: engineTitle(r.agent), size: tn('bp.chars', r.chars, { n: r.chars.toLocaleString(locale()) }), max: r.max.toLocaleString(locale()) })}<span class="show">{' · '}{t('eng.recapShow')}</span></span></summary>{#if got?.err}<div class="err" role="alert">{got.err}</div>{:else}<pre class="mono" lang={got ? 'en' : undefined}>{got?.text ?? t('common.loading')}</pre>{/if}</details>
{/snippet}

<svelte:window onclick={() => { skillsOpen = false; }} onkeydown={(e) => { if (e.key === 'Escape') skillsOpen = false; }} />
<div class="chat" class:spills={chatSpills} class:has-agent={agentOpen !== null} class:agent-docked={agentOpen !== null && agentDocked} bind:this={chatEl} bind:clientWidth={chatW} data-side-lower={sideLower ? '' : undefined} data-lower={lowerHalf ? '' : undefined} use:fullness={{ on: (f) => (chatSpills = f), part: '.chat-composer' }} use:foldTop use:dropOver>
  {#if staleShown}<div class="cached-mark" role="status"><Icon name={offline ? 'alert' : 'refresh'} size="s" /> {offline ? t('chat.cachedOffline', { when: when(Math.floor(cachedAt / 1000)) }) : t('chat.cachedAt', { when: when(Math.floor(cachedAt / 1000)) })}</div>{/if}
  <div class="log" bind:this={log} data-following={stick} onscroll={onLogScroll}>
    {#if hiddenCount > 0}<button class="earlier" onclick={showEarlier}>{t('chat.earlier', { n: hiddenCount })}</button>{:else if olderCount > 0}<button class="earlier" disabled={loadingOlder} onclick={loadOlder}>{t('chat.earlier', { n: Math.min(olderCount, HISTORY) })}</button>{/if}
    {#each visible as e, vi (e.seq)}
      {#if e.kind === 'user'}
        {@const note = taskNote(e)}
        {@const ia = answerMark(e.item_answer)}
        {#if e.bot_event}{@render botEventLine(e)}
        {:else if ia}{@render answerLine(e, ia)}
        {:else if note}
          {#if !work.hidden.has(note.id)}<details class="m sys muted task note"><summary>{note.status === 'completed' ? '✅' : note.status && note.status !== 'running' ? '⚠️' : '⏳'} {t('task.done')}{note.status ? ' · ' + note.status : ''}{note.summary ? ': ' + note.summary : ''}{note.meta ? ' · ' + note.meta : ''}</summary>{#if note.result}<pre class="mono res">{note.result.slice(0, 6000)}</pre>{/if}</details>{/if}
        {:else if cleanUser(userText(e)) || (e.content ?? []).some((b: any) => b.type === 'image')}
          <div class="m user" class:from-bot={!!e.from_bot} data-seq={e.seq} data-from-bot={e.from_bot?.id}>{#if e.from_bot}{@render fromBot(e.from_bot)}{/if}{#each e.content ?? [] as b}{#if b.type === 'text' && userBody(e, b.text)}{@const uv = userParts(userBody(e, b.text), !e.from_bot)}{#if uv.reports}<div class="sk muted xs"><Icon name="bell" size="s" /> {t('ntf.introLine')}</div>{/if}{#if uv.skills.length}<div class="sk muted xs"><Icon name="sparkles" size="s" /> {t('chat.skillsLine', { list: uv.skills.join(', ') })}</div>{/if}{#each uv.talk.filter((p) => p.kind === 'quote') as p, pi (pi)}{@render talkPart(p)}{/each}{#if uv.text}<div class="txt">{uv.text}</div>{/if}{#each uv.talk.filter((p) => p.kind !== 'quote') as p, pi (pi)}{@render talkPart(p)}{/each}{#if uv.files.length}<SentFiles files={uv.files} at={here} />{/if}{:else if b.type === 'image'}<div class="muted">📷 {t('agents.image')}{b.bytes ? ` · ${Math.round(b.bytes / 1024)} KB` : ''}</div>{/if}{/each}{#if inboxBot && inboxQid(e.qid) && !talkFrom.qid.has(e.qid as string)}{@const no = inboxQid(e.qid)}<span class="ib-done" title={t('ib.doneOf', { n: no })} data-inbox-done={no}><Icon name="check" size="s" /><span>{t('ib.done')}</span></span>{/if}{#if e.voice === true}<span class="said-aloud" data-said-aloud><Icon name="talk" size="s" />{t('talk.aloud')}</span>{/if}<span class="macts">{#if adapter.id === 'claude' && !e.from_bot && e.seq > eraSeq && !engNext && !readOnly}<button class="ma" title={t('edit.title')} onclick={() => startEdit(e)}><Icon name="edit" size="s" /></button>{/if}{#if !retired && !readOnly && e.seq > eraSeq}<button class="ma" title={t('fork.here')} onclick={() => forkAt(e)}><Icon name="git" size="s" /></button>{/if}</span></div>
        {/if}
        {@const from = talkOn ? talkFrom.qid.get(e.qid as string) ?? talkFrom.seq.get(e.seq) : undefined}{#if from}<TalkMark mark={from} under="said" />{/if}
        {#if steerUnread.has(e.seq)}<div class="msg-mark" data-steer-unread={e.seq}>{t('qu.steered')}</div>{/if}
        {#if typeof e.note === 'string'}{@render platformNote(e)}{/if}
      {:else if e.kind === 'assistant' && e.local}
        <div class="m cmd"><div class="ph muted"><Icon name="terminal" size="s" /> {t('cmp.commandOut')}</div>{#each e.content ?? [] as b}{#if b.type === 'text'}<Answer text={b.text} at={here} tiles={false}>{#snippet around(words)}<div class="out">{@render words()}</div>{/snippet}</Answer>{/if}{/each}</div>
      {:else if e.kind === 'assistant'}
        <!-- (the last text of a turn that ended quietly is the quiet mark: never shown) -->
        {@const qm = quietTurns.mark.get(e.seq)}
        {#each e.content ?? [] as b, bi}
          {#if b.type === 'text' && b.text?.trim() && qm !== bi}{@const sk = `${id}:${e.seq}`}<Answer text={b.text} at={here} turn={() => turnAt(events, e.seq, bi, here.dir, e.seq < turnFrom, (s, k) => quietTurns.mark.get(s) !== k, (w) => workerOf(w)?.cwd ?? '')} going={e.seq > turnFrom} born={born.get(e.seq)}>{#snippet around(words)}<div class="m agent" data-seq={e.seq} class:wide={/(^|\n)\s*(\||```|#{1,4} |[-*] |\d+\. )/.test(b.text)}>{@render words()}<span class="macts"><button class="ma speak" class:on={voice.speaking === sk} class:busy={voice.speakLoading === sk} aria-pressed={voice.speaking === sk} title={voice.speaking === sk ? t('voice.stop') : t('voice.speak')} onclick={() => speakMsg(sk, b.text ?? '')}><Icon name={voice.speaking === sk ? 'square' : 'volume'} size="s" /></button>{#if canShare}<button class="ma share" title={t('chat.share')} aria-label={t('chat.share')} onclick={() => shareText(b.text ?? '')}><Icon name="share" size="s" /></button>{/if}{#if notify.channels.some(c => c.enabled)}<button class="ma tochan" title={t('ntf.shareTo')} aria-label={t('ntf.shareTo')} aria-haspopup="menu" onclick={(ev) => toChannel(ev.currentTarget, e)}><Icon name="bell" size="s" /></button>{/if}</span></div>{/snippet}</Answer>
          {:else if b.type === 'thinking' && b.thinking}<details class="m think"><summary>💭 {t('agents.thinking')}</summary><div class="txt muted">{b.thinking}</div></details>
          {:else if b.type === 'tool_use' && botTool(b.name)}{@render botToolLine(b)}
          <!-- the subagents a turn starts are one line where the first of them was started; a command left in the background is a line
               of its own -->
          {:else if b.type === 'tool_use' && work.subs.has(b.id)}{#if work.lead.get(b.id) === b.id}<SpawnGroup ids={work.groups.get(b.id) ?? [b.id]} {work} now={secNow} {stopping} onopen={showAgent} onstop={stopSub} />{/if}
          {:else if b.type === 'tool_use' && work.bgs.has(b.id)}{@const bgc = work.bgs.get(b.id)}{#if bgc}<BgLine bg={bgc} now={secNow} {project} canRead={canTail} {stopping} onstop={stopBg} />{/if}
          {:else if b.type === 'tool_use'}
            <details class="m tool" class:err={toolResults[b.id]?.error}><summary><b>{adapterAt(e.seq).toolLabel(b.name)}</b> <span class="muted mono">{adapterAt(e.seq).toolSummary(b.name, b.input)}</span>{#if toolResults[b.id]} <span class="badge {toolResults[b.id].error ? 'bad' : 'ok'}">{toolResults[b.id].error ? t('agents.toolError') : t('agents.toolDone')}</span>{:else if working} <span class="badge run"><span class="spin"></span>{t('cmp.running')}</span>{/if}</summary>
              <pre class="mono">{JSON.stringify(b.input, null, 1)}</pre>{#if b.truncated}<button class="xs ghost expand" onclick={() => expandEvent(e.seq)}>{t('chat.showFull', { kb: Math.round((b.full_len ?? 0) / 1024) })}</button>{/if}{#if toolResults[b.id]}{@const tr = toolResults[b.id]}<pre class="mono res">{expanded.has(tr.seq) ? tr.text : tr.text.slice(0, 4000)}</pre>{#if tr.truncated || (tr.text.length > 4000 && !expanded.has(tr.seq))}<button class="xs ghost expand" onclick={() => expandEvent(tr.seq)}>{t('chat.showFull', { kb: Math.round(Math.max(tr.full, tr.text.length) / 1024) })}</button>{/if}{/if}{#if toolResults[b.id]?.declined && adapter.id === 'antigravity' && e.seq > eraSeq && !engNext && !readOnly}<div class="row" style="gap:6px; margin-top:6px;"><button class="primary mini" disabled={allowRetrying !== null} onclick={() => allowRetry(b.id)} title={t('agents.allowRetryHint')}>{allowRetrying === b.id ? t('agents.allowRetrying') : t('agents.allowRetry')}</button></div><div class="live-slot" role="alert" data-allow-refused={b.id}>{#if allowRefused && allowRefused.id === b.id}<p class="allow-refused">{allowRefused.text}</p>{/if}</div>{/if}
              {#if subs[b.id]?.length}<details class="sub"><summary>🤖 {t('sub.title')} · {tn('sub.messages', subs[b.id].length)}</summary>{#each subs[b.id] as se (se.seq)}{#if se.kind === 'assistant'}{#each se.content ?? [] as sb}{#if sb.type === 'text' && sb.text?.trim()}<Answer text={sb.text} at={here} tiles={false}>{#snippet around(words)}<div class="sm">{@render words()}</div>{/snippet}</Answer>{:else if sb.type === 'tool_use'}<div class="muted mono xs">▸ {adapterAt(se.seq).toolLabel(sb.name)} {adapterAt(se.seq).toolSummary(sb.name, sb.input)}</div>{/if}{/each}{/if}{/each}</details>{/if}</details>
          {/if}
        {/each}
      {:else if e.kind === 'permission_request'}
        {#if !lowerIds.has(e.request_id)}{@render permCard(e)}{/if}
      {:else if e.kind === 'permission_result'}
        <!-- (one answered on another device is said by the card itself) -->
        {#if !elsewhere.has(e.request_id) || !visible.some((x) => x.kind === 'permission_request' && x.request_id === e.request_id)}<div class="m sys muted">{e.behavior === 'allow' ? '✅' : '⛔'} {e.tool_name} · {elsewhere.has(e.request_id) ? `${elseWords(e)} · ${when(Math.floor(e.ts / 1000))}` : e.behavior === 'allow' ? t('agents.allowed') : t('agents.denied')}{e.auto ? ' · ' + t('perm.auto') : e.remember ? ' · ' + t('agents.remembered') + (e.rules?.length ? ': ' + e.rules.join(', ') + ' (' + scopeLabel(e.scope) + ')' : '') : ''}</div>{/if}
      {:else if e.kind === 'history_truncated'}
        <div class="m sys muted cut">✂ {t('edit.cut')}</div>
      {:else if e.kind === 'forked'}
        <div class="m sys muted">⑂ {t('fork.row', { from: (e.from ?? '').slice(0, 8) })}</div>
      {:else if e.kind === 'task'}
        {#if work.hidden.has(e.task_id)}<!-- said by the group of subagents or by the command's own line -->
        {:else if e.subtype === 'task_started'}<div class="m sys muted task">⏳ {t('task.started')}: {e.description || e.task_type || e.task_id}</div>
        {:else if (e.subtype === 'task_notification' || ['completed', 'failed', 'killed', 'stopped', 'cancelled', 'error'].includes(e.status)) && !notedTasks.has(e.task_id)}<div class="m sys muted task">{e.status === 'completed' ? '✅ ' + t('task.done') : ['killed', 'stopped', 'cancelled'].includes(e.status) ? '⏹ ' + t('task.stopped') : '⚠️ ' + t('task.failed')}{e.summary ? ': ' + e.summary : ''}{#if e.output_file}{' '}· <span class="mono xs">{t('task.output')}: {e.output_file}</span>{/if}</div>{/if}
      {:else if e.kind === 'result'}
        {#each talkEnds.get(e.seq) ?? [] as m (m.id)}<TalkMark mark={m} under="answer" />{/each}
        <!-- a turn that ended quietly having said and done nothing else is "Nothing to report" (what it cost — in its title); one that said or
             did something keeps the line of the turn as any turn has it -->
        {#if e.unsaid === true}<div class="m bot-event unsaid" data-unsaid><Icon name="bot" size="s" /><span>{t('rq.unsaid')} <b>{e.text}</b></span></div>{/if}
        {#if quietTurns.bare.has(e.seq)}<div class="m sys muted turn quiet-turn" data-quiet title={turnParts(e).join(' · ')}><Icon name="check" size="s" /> {t('rq.quiet')}</div>
        {:else if e.num_turns !== 0 || e.is_error || e.stopped}<div class="m sys muted turn" data-quiet={e.quiet === true ? 'did' : undefined}>{turnParts(e).join(' · ')}</div>{/if}
      {:else if talks.has(e.seq)}{@render talkRow(talks.get(e.seq)!)}
      {:else if e.kind === 'exit'}
        {#if e.quiet !== true && !gone.has(e.seq)}<div class="m sys muted">⏹ {t('agents.sessionExited')}</div>{/if}
      {:else if e.kind === 'interrupt'}
        <div class="m sys muted"><Icon name="square" size="s" /> {t('agents.interrupted')}</div>
      {:else if e.kind === 'error'}
        <div class="m sys" style="color: var(--bad);">⚠️ {e.message}</div>
      {:else if e.kind === 'model'}
        <div class="m sys muted"><Icon name="cpu" size="s" /> {e.model ?? t('agents.modelDefault')}</div>
      {:else if e.kind === 'permission_mode'}
        <div class="m sys muted"><Icon name="shield" size="s" /> {adapterAt(e.seq).modeLabel(e.mode, e.seq > eraSeq ? caps : null)}</div>
      {:else if e.kind === 'effort'}
        <div class="m sys muted"><Icon name="zap" size="s" /> {t('cmp.effort')}: {adapterAt(e.seq).effortLabel(e.effort)}</div>
      {:else if e.kind === 'thinking'}
        <div class="m sys muted"><Icon name="layers" size="s" /> {t('cmp.thinking')}: {e.max_thinking_tokens ?? 'auto'}</div>
      {:else if e.kind === 'tier'}
        <div class="m sys muted"><Icon name="zap" size="s" /> {t('cmp.fast')}: {e.tier ?? 'off'}</div>
      {:else if e.kind === 'cache_ttl'}
        <div class="m sys muted"><Icon name="refresh" size="s" /> {t('cmp.cacheTtl')}: {e.ttl ?? 'auto'}</div>
      {:else if itemRow(e)}{@render itemLine(e)}
      {:else if reqRow(e)}{@render requestLine(e)}
      {:else if e.kind === 'system' && (e.subtype === 'provider_error' || e.subtype === 'thread_restarted')}{@render engineLine(e)}
      {:else if e.kind === 'system' && e.subtype === 'engine_switched'}{@const mv = movedOf(e)}{#if mv}{@render movedLine(mv, e.ts)}{/if}
      {:else if e.kind === 'system' && e.subtype === 'recap_sent' && recapOf(e)}{@render recapLine(e.seq, e.ts, recapOf(e)!)}
      {:else if e.kind === 'system' && e.subtype === 'permission_denied'}
        <div class="m sys muted">⛔ {JSON.stringify(e.data?.message ?? e.data).slice(0, 200)}</div>
      {:else if e.kind === 'system' && (e.subtype === 'agent_note' || e.subtype === 'agentd_restart' || e.subtype === 'recap_sent')}
        {@const rep = noteRepeat(vi)}
        <!-- the notes of the limit, of the owner's pause, of the core's spending stop, of a new sign-in taken and of the core's move
             at a sign-in's limit (its own words — with the time of the limit's reset, which its fields do not carry — are the line's
             title) by their fields, in the app's words; any other note — its text, as before -->
        {@const nv = e.subtype === 'agent_note' ? noteOf(e.data, info?.bot?.kind === 'worker', stopLifted.has(e.seq), !!info?.bot) : null}
        {#if rep}<div class="m sys muted" class:restart={e.subtype === 'agentd_restart'} data-seq={typeof e.answers === 'number' ? e.seq : undefined} class:held-note={!!nv} data-waits={e.data?.waits_for === 'slot' ? 'slot' : undefined} data-note={nv?.kind} title={nv?.core ? noteWords(e) || undefined : undefined}>{#if e.data?.waits_for === 'slot'}⏳{:else if nv}<Icon name={nv.kind === 'paused' || nv.kind === 'stop' ? 'pause' : nv.kind === 'unpaused' || nv.kind === 'spendOver' ? 'play' : nv.kind === 'continued' ? 'refresh' : nv.kind === 'stood' ? 'alert' : nv.kind === 'account' ? 'key' : 'gauge'} size="s" />{:else}<Icon name={e.subtype === 'agentd_restart' || e.subtype === 'recap_sent' ? 'refresh' : 'info'} size="s" />{/if} {nv ? nv.text : noteWords(e)}{#if rep > 1}<span class="rep" title={t('feed.repeated', { n: rep })}>×{rep}</span>{/if}</div>{/if}
      {:else if e.kind === 'new_line'}
        <div class="new-line" data-new-line role="separator"><span>{t('rd.line', { when: when(Math.floor(e.ts / 1000)) })}</span></div>
      {/if}
      {#each talkLines.get(e.seq) ?? [] as l (l.seq)}{@render talkLine(l)}{/each}
    {/each}
    {#if live}<Answer text={live} at={here} live>{#snippet around(words)}<div class="m agent live" class:wide={/(^|\n)\s*(\||```|#{1,4} |[-*] |\d+\. )/.test(live)}>{@render words()}<span class="caret"></span></div>{/snippet}</Answer>
    {:else if working}<div class="m agent typing" title={t('cmp.typing')}><span></span><span></span><span></span></div>{/if}
    {#if !events.length}<div class="muted" style="padding: 12px;" data-feed-empty>{conn === 'live' ? (readOnly ? '' : t(anyFile ? 'cf.empty' : takesImages ? 'agents.emptyChat' : 'agents.emptyChatNoImages')) : wsDown ? t('ib.feedDown') : t('agents.connecting')}</div>{/if}
  </div>
  {#if !stick && unread > 0}<button class="jump" onclick={jumpDown}>↓ {tn('chat.unread', unread)}</button>{/if}
  {#if reading.up}<button class="to-new" data-to-new onclick={toNew}>↑ {reading.line ? t('rd.up', { when: when(Math.floor(reading.line.ts / 1000)) }) : t('rd.upFar')}</button>{/if}
  {#if readOnly}
  <div class="composer chat-composer retired" role="status" data-room-place={room?.id ?? 'gone'}><Icon name="room" size="s" /><span>{!room ? t('rm.placeGone') : t('rm.place', { room: room.name || '…' })}</span>{#if room && !overRoom}<button class="sm" data-room-open onclick={() => ui.openRoom(room.id)}>{t('rm.open')}</button>{/if}</div>
  {:else if retired}
  <div class="composer chat-composer retired" role="status" data-retired={info?.agent}><Icon name="info" size="s" /><span>{t('eng.retired', { name: retired })}</span></div>
  {:else}
  <div bind:this={composerEl} class="composer chat-composer" class:busy={working} class:dragging class:asked={lowerAsks.length > 0} class:overfull={composerFull} use:fullness={(f) => (composerFull = f)} role="region" aria-label={t('cmp.messageLabel')} aria-busy={draftState.sending} ondragover={(e) => { if (e.dataTransfer?.types.includes('Files')) { e.preventDefault(); dragging = true; } }} ondragleave={() => (dragging = false)} ondrop={onDrop}>
    {#if lowerAsks.length}<div class="lower-ask" data-lower-ask>{#each lowerAsks as e (e.request_id)}{@render permCard(e)}{/each}</div>{/if}
    {#if sideLower && lead}<div class="side-lead">{@render lead()}</div>{/if}
    <TalkStrip {project} {id} {info} voice={talkVoice} doing={talkDoing} free={modeValue === 'bypassPermissions' ? adapter.modeLabel(modeValue, caps) : ''} />
    <div class="composer-state">
      <span class="composer-status" class:warn={conn !== 'live' || status === 'waiting' || (waitsBudget && !working)} role="status"><span class="dot {conn !== 'live' ? 'waiting' : working ? 'working' : status === 'waiting' || waitsBudget ? 'waiting' : status === 'error' || cutOff(info) ? 'failed' : waitsSlot ? '' : status === 'idle' || sleeping ? 'ok' : ''}"></span>{draftState.readingImages ? t('common.loading') : connectionLabel}</span>
      <span class="composer-compact-mode" title={t('cmp.modeHint')}><Icon name="shield" size="s" /><span class="ell">{adapter.modeLabel(modeValue, caps)}</span></span>
      <button class="composer-mode-summary composer-narrow" title={t('cmp.modeHint')} aria-haspopup="dialog" aria-expanded={modesOpen} data-mode-panel="mode" onclick={(e) => { e.stopPropagation(); showModes(e.currentTarget, true); }}><Icon name="shield" size="s" /><span class="ell">{adapter.modeLabel(modeValue, caps)}</span></button>
      {#if ctx}<button class="ctl ctx composer-context" class:warn={ctx.threshold ? ctx.used >= ctx.threshold * 0.9 : ctx.pct >= 80} title={t('cmp.contextDetails', { used: fmtTokens(ctx.used), window: fmtTokens(ctx.window), pct: ctx.pct })} aria-label={`${t('cmp.context')} ${ctx.pct}%`} aria-haspopup="menu" onclick={(e) => { e.stopPropagation(); ctxMenu(e.currentTarget as HTMLElement); }}><span class="ring" style="--p: {Math.max(0, Math.min(100, ctx.pct))}"></span><span class="lbl"><span class="cw">{t('cmp.context')}</span> <b class="num">{ctx.pct}%</b></span></button><span class="composer-short-context" class:warn={ctx.threshold ? ctx.used >= ctx.threshold * 0.9 : ctx.pct >= 80}><span class="ring" style="--p: {Math.max(0, Math.min(100, ctx.pct))}"></span>{t('cmp.context')} <b class="num">{ctx.pct}%</b></span>{/if}
      {#if voice.reading}<button class="ctl composer-reading" title={t('voice.readingStop')} aria-label={t('voice.readingStop')} onclick={() => voice.clearQueue()}><Icon name="volume" size="s" /><span class="lbl">{t('voice.reading')}</span><Icon name="square" size="s" /></button>{/if}
      {#if limits}<button class="ctl composer-limit" class:warn={limits.status !== 'rejected' && (limits.status === 'allowed_warning' || limits.top.pct >= 80)} class:bad={limits.status === 'rejected'} title={t('lim.chipHint', { win: winLabel(limits.top.id), pct: limits.top.pct })} aria-haspopup="menu" onclick={(e) => { e.stopPropagation(); limitMenu(e.currentTarget as HTMLElement); }}><Icon name="gauge" size="s" /><span class="lbl">{winLabel(limits.top.id)} <b class="num">{limits.top.pct}%</b></span></button>{/if}
    </div>
    {#if conn !== 'live' && connectedOnce && !wsDown}<div class="composer-notice" role="status"><Icon name="refresh" size="s" />{t('cmp.connectionLost')}</div>{/if}
    {#if resuming && !engLeft && conn === 'live'}<div class="composer-notice info"><Icon name="play" size="s" />{info?.tui ? t('agents.tuiHint') : t('agents.exitedHint')}</div>{/if}
    <!-- the bot's new sign-in this conversation takes later (`account_next`) -->
    {#if accountNext}<div class="composer-notice info account-next" data-account-next={accountNextOf(info)?.why}><Icon name="key" size="s" /><span>{accountNext}</span></div>{/if}
    {#if outbox.length}<div class="composer-notice outbox" role="status"><Icon name="cloudoff" size="s" /><span title={outboxSaid} use:unfold={foldKey}>{outboxSaid}</span>{#each outbox as o (o.id)}<button class="xs ghost outbox-drop" title={o.text} onclick={() => dropOutbox(o.id)}>{t('outbox.drop')}</button>{/each}</div>{/if}
    {#if budget}<div class="composer-notice budget" class:bad={budget.blocked} role={budget.blocked ? 'alert' : 'status'}><Icon name="alert" size="s" /><span>{budget.blocked ? t('budget.stopped', { scope: budget.scope === 'total' ? t('models.all') : budget.scope, spent: money(budget.spent), limit: money(budget.per_day) }) : t('budget.warn', { pct: Math.round(budget.pct), scope: budget.scope === 'total' ? t('models.all') : budget.scope, spent: money(budget.spent), limit: money(budget.per_day) })}</span><button class="xs ghost" onclick={() => { ui.section = 'models'; }}>{t('budget.open')}</button></div>{/if}
    {#if status === 'waiting' && !lowerAsks.length}<div class="composer-notice decision"><Icon name="shield" size="s" /><span>{t('cmp.needsDecision')}{#if pendingRequest?.tool_name}{' '}· {pendingRequest.question ? t('agents.question') : pendingRequest.tool_name}{/if}</span><button class="xs ghost" onclick={jumpDecision}>{t('cmp.jumpDecision')} <Icon name="arrowUR" size="s" /></button></div>{/if}
    <!-- (the words of a send that failed — and of what a press of the inbox came to, below — in a span of their own: with a phone's
         keyboard open, and on a phone, two lines at most, whole in their title, as the words of a hold are (app.css); cut, they are
         a button that opens them whole — a touch screen opens no title (unfold.ts)) -->
    {#if draftState.error}<div class="composer-error" role="alert"><span title={errorWhole?.of === draftState.error ? errorWhole.title : draftState.error} use:unfold={foldKey}>{draftState.error}</span></div>{/if}
    <!-- the answer to this draft's message through the host's inbox did not come: said while the draft is that message — after a visit to
         another conversation and after a reload too; an edit of the draft ends the words with its request_id -->
    {#if unsure}<div class="composer-error" role="alert" data-inbox-unsure><span title={t('ib.unsure')} use:unfold={foldKey}>{t('ib.unsure')}</span></div>{/if}
    {#if draftState.images.length}<div class="thumbs">{#each draftState.images as im, i}<span class="thumb"><img src={im.url} alt={im.name} />{#if !draftState.waits}<button class="x" aria-label={t('cmp.removeAttachment', { name: im.name })} onclick={() => draftState.images.splice(i, 1)}>×</button>{/if}</span>{/each}</div>{/if}
    <!-- files of any kind, on their way to the host from the moment they are chosen, and what a message that was sent waits for -->
    {#if noFit}<div class="composer-error" role="alert" data-files-unfit>{noFit}</div>{/if}
    <ChatFiles d={draftState} at={DRAFT} ws={project} />
    {#if draftState.editing}<div class="editbar"><Icon name="edit" size="s" /> {t('edit.banner', { n: draftState.editing.seq })}<span class="sp"></span>{#if !draftState.waits}<button class="xs ghost" onclick={cancelEdit}>{t('rt.cancel')}</button>{/if}</div>{/if}
    <!-- why what is queued waits, once over the messages it is about: for one of the bot's slots; for the owner's word, the budget of the
         conversation holding the bot's events — with the sum; the owner's message goes as always and starts the count anew. A live region
         that is always there: its words come and go, so that a screen reader says them (the words of a hold — the limit of the sign-in, the
         spending stop, the pause — are cut to two lines on a phone, whole in their title alone: cut, they are a button that opens them
         whole, as the words of an error are — unfold.ts) -->
    <div class="live-slot" role="status" data-queue-why>{#if downSaid}<div class="composer-notice held-why ib-down" class:limit={downSpent} data-ib-down={proj?.status ?? ''}><Icon name={downSpent ? 'gauge' : 'moon'} size="s" /><span title={downSaid} use:unfold={foldKey}>{downSaid}</span></div>{:else if waitsSlot}<div class="composer-notice slot" data-waits="slot"><span class="hourglass" aria-hidden="true">⏳</span><span>{slotWhy}</span></div>{:else if hold}<div class="composer-notice held-why" class:limit={hold.kind === 'limit' || hold.kind === 'spend' || hold.until != null} data-waits={hold.kind} data-held-until={hold.until ?? undefined}><Icon name={hold.kind === 'pause' ? 'pause' : hold.kind === 'settings' ? 'settings' : hold.kind === 'off' ? 'square' : hold.kind === 'day' ? 'wallet' : 'gauge'} size="s" /><span title={holdWords} use:unfold={foldKey}>{holdWords}</span></div>{:else if waitsBudget}<div class="composer-notice thread-budget" data-waits="budget"><Icon name="wallet" size="s" /><span>{budgetWhy}</span></div>{/if}</div>
    <!-- the owner's answer to a bot's question waits in the queue without "×": what taking it out would do the adapter does
         not say (the debt of the answer stands until the engine has it, and it would come back by itself) — it goes after the
         turn. So does the wake of a wait: the wait stands until the engine has its wake, and the adapter's clock would put a
         wake taken out back under the same `qid` within a tick. It goes after the turn; one the budget holds waits for the
         owner's word, as its mark says -->
    <!-- what a hold keeps waits in the words of the hold (`heldWord`: "goes at 14:00", "waits for the pause to be lifted", "scheduled
         — waits for the pause to be lifted"); the request the usage limit cut, once more, is no new message of the owner's — its text,
         not to edit ; the wake of a wait has "×" that ends the wait (only with the service's `bot_pause`) -->
    <!-- (the queue a hold keeps, on a phone or with its keyboard open, has a height of its own and scrolls in itself: the composer stays
         on the screen; elsewhere the cards stand in the composer as before) -->
    <!-- the shelf of what works beside the conversation, and the queue's own line — how many wait and why; after the owner's stop the
         queue waits for his word ("Clear", "Continue") -->
    <!-- the bot's workers this chat started, over the shelf of its own turn -->
    {#if dockBot}<WorkersDock bot={dockBot} chat={id} />{/if}
    {#if shelf.length}<BgShelf items={shelf} now={secNow} name={id} {working} {stopping} onopen={shelfOpen} onstop={shelfStop} onstopall={stopAllWork} />{/if}
    {#if queueHead}<QueueHead {project} {id} agent={info?.agent ?? 'claude'} n={queueN} paused={queuePaused} until={queueLimit} onclear={clearQueue} onresume={resumeQueue} />{/if}
    <div class="qlist" class:held={!!hold || waitsSlot || waitsBudget || inboxShown.length > 0} data-queue-list>
    {#each queued as q (q.id)}{@const note = queuedNote(q)}{@const answer = !!answerMark(q.item_answer)}{@const wake = q.bot_event?.type === 'wait_over'}{@const held = waitsBudget && heldByBudget(q)}{@const qk = queueKind(q)}{@const hw = waitsSlot || held ? null : heldWord(q, hold, queued)}{@const wn = wake && canEnd && typeof q.bot_event?.wait === 'number' && Number.isSafeInteger(q.bot_event.wait) && q.bot_event.wait > 0 ? q.bot_event.wait : null}<div class="qcard" class:slot={waitsSlot} class:held={held || !!hw?.held} data-queued={q.id} data-waits={waitsSlot ? 'slot' : held ? 'budget' : hw?.held ? hold?.kind : undefined} data-queue-kind={qk ?? undefined}><span class="muted xs" data-queue-label>⏳ {waitsSlot ? t('bots.th.slot') : held ? t('wait.budget.held') : [qk === 'retry' ? t('pz.q.retry') : '', hw?.text ?? ''].filter(Boolean).join(' · ') || (inboxBot && inboxQid(q.qid) ? t('ib.q.queued') : t('queue.label'))}</span>{#if note}<span class="txt ell" title={note}>{note}</span>{:else if qk === 'retry'}<span class="txt ell" title={qtext(q)} data-retry-text>{qtext(q)}</span>{:else}{@const qp = qparts(q)}<button class="txt ell asl" title={t('queue.edit')} onclick={() => editQueued(q)}>{qp.words || files.namesOf(qp.files)}</button>{#if qp.files.length}<SentFiles files={qp.files} />{/if}{/if}{#if answer}<span class="muted xs q-after" data-queued-answer>{t('ask.queuedAfter')}</span>{:else if wake}{#if !held && !hw}<span class="muted xs q-after" data-queued-wake>{t('ask.queuedAfter')}</span>{/if}{#if wn}{#if endArm === q.id}<button class="xs end-sure" data-wait-end={wn} data-wait-end-sure aria-disabled={endBusy ? 'true' : undefined} title={t('pz.x.hint')} aria-label={t('pz.x.sureOf', { what: note ?? '' })} onclick={() => endWait(q)} onkeydown={(e) => { if (e.key === 'Escape') { e.preventDefault(); e.stopPropagation(); void disarmEnd(q.id, true); } }} onblur={() => void disarmEnd(q.id, false)}>{t('pz.x.sure')}</button>{:else}<button class="x" data-wait-end={wn} aria-disabled={endBusy ? 'true' : undefined} title={t('pz.x.hint')} aria-label={t('pz.x.endWake', { what: note ?? '' })} onclick={() => armEnd(q.id)}>×</button>{/if}{/if}{:else}{#if canSteer && !note && !qk && !q.bot_event && !q.from_bot}<button class="xs ghost q-now" data-queue-now={q.id} title={t('qu.nowHint')} disabled={steering !== null} onclick={() => steerNow(q)}>{t('qu.now')}</button>{/if}<button class="x" title={t('rt.cancel')} aria-label={t('rt.cancel')} onclick={() => unqueue(q.id)}>×</button>{/if}</div>{/each}
    <!-- what of this conversation waits in the host's inbox or did not go — a card each, where the message would stand, with "queued N ·
         not delivered M" over them; what the adapter took is its queue's card above (`in:<n>`). (`running` — by the workspace's status, as
         the service counts it: a record the adapter has while its agent does not answer has no "Remove" the service would refuse) -->
    {#if inboxShown.length}<div class="ib-list" data-inbox-list><div class="ib-count muted xs" data-inbox-count><Icon name="inbox" size="s" /><span>{t('ib.strip', { counts: inboxCount })}</span></div>
    {#each inboxShown as e (e.n)}<BotInboxCard entry={e} running={wsRunning} busy={inboxBusy?.n === e.n ? inboxBusy.action : null} onact={onInboxAct} />{/each}</div>{/if}
    </div>
    <!-- (the words of a send whose record stands under the composer anyway are for a screen reader alone — `quiet`: a plain span in the
         same live region, with no "×" the keyboard would come to and not see) -->
    <div class="live-slot" role="status" data-inbox-said>{#if inboxSaid && !inboxSaid.bad}{#if inboxSaid.quiet}<span class="vh" data-inbox-answer="ok" data-inbox-quiet><span>{inboxSaid.text}</span></span>{:else}<div class="composer-notice wait-ended" tabindex="-1" data-inbox-answer="ok"><Icon name="inbox" size="s" /><span title={inboxSaid.title ?? inboxSaid.text} use:unfold={foldKey}>{inboxSaid.text}</span><button class="xs ghost" aria-label={t('common.close')} onclick={() => (inboxSaid = null)}>×</button></div>{/if}{/if}</div>
    <div class="live-slot" role="alert" data-inbox-refused>{#if inboxSaid?.bad}{#if inboxSaid.quiet}<span class="vh" data-inbox-answer="refused" data-inbox-quiet><span>{inboxSaid.text}</span></span>{:else}<div class="composer-notice wait-ended bad" tabindex="-1" data-inbox-answer="refused"><Icon name="alert" size="s" /><span title={inboxSaid.title ?? inboxSaid.text} use:unfold={foldKey}>{inboxSaid.text}</span><button class="xs ghost" aria-label={t('common.close')} onclick={() => (inboxSaid = null)}>×</button></div>{/if}{/if}</div>
    <!-- what came of "×" at a wake: in live regions that are always there, as the rest of the part has them; its words take the
         keyboard's focus (`endWait`) -->
    <div class="live-slot" role="status" data-wait-said>{#if endSaid && !endSaid.bad}<div class="composer-notice wait-ended" tabindex="-1" data-wait-ended="ended"><Icon name="check" size="s" /><span>{endSaid.text}</span><button class="xs ghost" aria-label={t('common.close')} onclick={() => (endSaid = null)}>×</button></div>{/if}</div>
    <div class="live-slot" role="alert" data-wait-refused>{#if endSaid?.bad}<div class="composer-notice wait-ended bad" tabindex="-1" data-wait-ended="refused"><Icon name="alert" size="s" /><span>{endSaid.text}</span><button class="xs ghost" aria-label={t('common.close')} onclick={() => (endSaid = null)}>×</button></div>{/if}</div>
    {#each scheduled as sm (sm.id)}<div class="qcard sched"><span class="muted xs">🕒 {t('sched.label')} · {when(sm.at)}</span><span class="txt ell">{sm.content}</span><button class="x" title={t('rt.cancel')} onclick={() => unschedule(sm.id)}>×</button></div>{/each}
    {#if popup}
      <div class="popup" role="listbox" use:fitAbove={false}>
        <div class="pk muted">{popup.kind === 'cmd' ? t('cmp.commands') : t('cmp.files')}{#if popup.loading}{' '}· {t('common.loading')}{/if}</div>
        {#each popup.items as it, i (it.insert)}<button class="pi" class:sel={i === popup.sel} role="option" aria-selected={i === popup.sel} onmousedown={(e) => e.preventDefault()} onclick={() => pickPopup(it)}><span class="pn mono">{it.label}</span>{#if it.hint}<span class="ph mono muted">{it.hint}</span>{/if}{#if it.desc}<span class="pd muted">{it.desc}</span>{/if}</button>{/each}
        {#if !popup.items.length && !popup.loading}<div class="pk muted">{t('cmp.noMatches')}</div>{/if}
      </div>
    {/if}
    <!-- where the next message goes, over the field on every screen; while the engine of now is busy — what comes first; a new engine that has not answered —
         the way back; a bot's main chat that did not go with its bot — why. A live region that is always there: its words are said as they change -->
    <div class="live-slot" role="status" data-engine-slot>
      {#if engNext && nextAdapter}<div class="composer-notice eng-next" class:two-acts={engNext.waits === 'tasks'} data-engine-next={engNext.agent} data-engine-waits={engNext.waits ?? undefined}><Icon name={nextAdapter.icon} size="s" /><span title={engSays} use:unfold={foldKey}>{engSays}</span>{#if engNext.waits === 'tasks'}<button class="xs ghost" data-engine-nowait disabled={engBusy} onclick={engineNoWait}>{t('eng.noWait')}</button>{/if}<button class="xs ghost" data-engine-cancel title={t('eng.cancel')} aria-label={t('eng.cancel')} disabled={engBusy} onclick={cancelEngine}><b class="w">{t('eng.cancel')}</b><b class="cross" aria-hidden="true">×</b></button></div>
      {:else if engUndone?.note}<div class="composer-notice eng-next" data-engine-undone><Icon name={adapter.icon} size="s" /><span title={engUndone.note} use:unfold={foldKey}>{engUndone.note}</span></div>
      {:else if engBot && botEngine.said(engBot)}<div class="composer-notice eng-next" data-engine-bot={engBot.state}><Icon name={adapterFor(engBot.to).icon} size="s" /><span title={botEngine.said(engBot)} use:unfold={foldKey}>{botEngine.said(engBot)}</span><button class="xs ghost" data-engine-cancel disabled={engBusy} onclick={cancelEngine}>{t('eng.leftGo', { old: engineTitle(engBot.from) })}</button></div>
      {:else if engLeft}<div class="composer-notice eng-next" data-engine-left={engLeft.agent}><Icon name={adapterFor(engLeft.agent).icon} size="s" /><span title={t('eng.left', { engine: adapter.name })} use:unfold={foldKey}>{t('eng.left', { engine: adapter.name })}</span><button class="xs ghost" data-engine-return title={t('eng.ownWill')} disabled={engBusy} onclick={engineReturn}>{t('eng.leftGo', { old: engineTitle(engLeft.agent) })}</button></div>{/if}
    </div>
    <div class="in composer-input">
      <textarea bind:this={ta} rows="2" bind:value={typed, type} aria-label={t('cmp.messageLabel')} oninput={onInput} onkeydown={onKey} onclick={updatePopup} onpaste={onPaste} placeholder={t('cmp.placeholderPhone')}></textarea>
    </div>
    {#if skillsOpen}
      <div class="modes skills-pop" role="dialog" tabindex="-1" aria-label={t('cmp.skills')} use:fitAbove use:popoverFocus onkeydown={popoverKeys} onclick={(e) => e.stopPropagation()}>
        <div class="mh"><span>{t('cmp.skills')}</span><span class="sp"></span><button class="icon xs ghost" aria-label={t('common.close')} onclick={() => (skillsOpen = false)}><Icon name="x" size="s" /></button></div>
        {#if !skillsAll.length}{#if skillsErr}<div class="err skills-err" role="alert">{skillsErr}</div>{:else}<div class="muted sm" style="padding: 8px 10px">{t(skillsErr === null ? 'common.loading' : 'cmp.skillsEmpty')}</div>{/if}{/if}
        {#each skillsAll.length ? skillsAll : skillsLeft as sk (sk.name)}
          <label class="mode sk" data-skill={sk.name}><input type="checkbox" checked={skillSel.includes(sk.name)} onchange={() => toggleSkill(sk.name)} /><span class="mi-t"><b>{sk.name}</b><span class="muted">{sk.description}</span></span>{#if skillsRead.includes(sk.name)}<span class="muted xs">{t('cmp.skillSent')}</span>{/if}</label>
        {/each}
        <div class="muted xs" style="padding: 6px 10px 8px">{t('cmp.skillsHint')}</div>
        <!-- the catalog is made and edited in "Settings → Skills" -->
        <button type="button" class="link xs skills-manage" onclick={() => { skillsOpen = false; ui.settingsTab = 'skills'; ui.section = 'settings'; ui.popen = false; }}><Icon name="book" size="s" /> {t('skl.manage')}</button>
      </div>
    {/if}
    <div class="composer-toolbar">
      <div class="tools composer-controls">
        <button class="ctl model composer-control" data-next-engine={engNext?.agent} title={`${chipSays}\n${t('mk.chipTitle')}`} aria-label={`${chipSays}. ${t('mk.chipTitle')}`} aria-haspopup="dialog" aria-expanded={pickerOpen} data-model-picker onclick={(e) => { e.stopPropagation(); showPicker('search', e.currentTarget, true); }}>{#if engNext && nextAdapter}<span class="mk-from"><Icon name={adapter.icon} size="s" /><span aria-hidden="true">→</span></span><Icon name={nextAdapter.icon} size="s" /><span class="lbl">{nextModel}</span>{#if engNext.effort}<span class="mk-eff">{engNext.effort}</span>{/if}{:else}<Icon name={adapter.icon} size="s" /><span class="lbl">{adapter.modelLabel(info?.model, caps)}</span>{#if info?.effort && (caps?.features?.effort ?? true)}<span class="mk-eff">{info.effort}</span>{/if}{/if}{#if info?.service_tier && !engNext}<span class="mk-zap" role="img" aria-label={t('mk.fast')}><Icon name="zap" size="s" /></span>{/if}{#if routeNow}<span class="mk-route {routeLvl}">{t('mk.kind.' + routeNow)}</span>{/if}<Icon name="chevD" size="s" /></button>
        <button class="ctl mode composer-control composer-secondary" title={t('cmp.modesHint')} aria-haspopup="dialog" aria-expanded={modesOpen} data-mode-panel="mode" onclick={(e) => { e.stopPropagation(); showModes(e.currentTarget, true); }}><Icon name="shield" size="s" /><span class="lbl">{adapter.modeLabel(modeValue, caps)}</span></button>
        {#if skillSel.length}<button class="ctl skills on composer-control composer-secondary" title={t('cmp.skillsHint')} aria-haspopup="dialog" aria-expanded={skillsOpen} onclick={(e) => { e.stopPropagation(); skillsOpenToggle(); }}><Icon name="sparkles" size="s" /><span class="lbl">{t('cmp.skills')} · {skillSel.length}</span></button>{/if}
        <button class="ctl more composer-control composer-more" title={t('cmp.parameters')} aria-label={t('cmp.parameters')} aria-haspopup="menu" onclick={(e) => { e.stopPropagation(); moreMenu(e.currentTarget as HTMLElement); }}><Icon name="settings" size="s" /><span class="more-label">{t('cmp.parameters')}{skillSel.length ? ` · ${skillSel.length}` : ''}</span></button>
      </div>
      <div class="composer-actions">
        <input bind:this={attachmentInput} type="file" accept={anyFile ? undefined : 'image/*'} multiple hidden onchange={attach} />
        <!-- (dictation has no microphone while the chat is being talked with: the conversation holds it) -->
        {#if !talkHere}<Mic onText={onVoice} {onPartial} />{/if}
        {#if takesImages || anyFile}<button class="attach composer-attach" title={t(anyFile ? 'cf.attach' : 'agents.attach')} aria-label={t(anyFile ? 'cf.attach' : 'agents.attach')} disabled={!!draftState.waits} onclick={() => attachmentInput?.click()}><Icon name="clip" /></button>{/if}
        {#if phone() && takesImages}<input bind:this={cameraInput} type="file" accept="image/*" capture="environment" hidden onchange={attach} /><button class="attach cam composer-attach" title={t('chat.camera')} aria-label={t('chat.camera')} disabled={!!draftState.waits} onclick={() => cameraInput?.click()}><Icon name="camera" /></button>{/if}
        {#if working || status === 'waiting'}<button class="stop composer-attach" onclick={interrupt} disabled={conn !== 'live'} title={t('agents.stopTurn')} aria-label={t('agents.stopTurn')}><Icon name="square" size="s" /></button>{/if}
        {#if talkBtn}<button class="composer-send composer-talk" title={t('talk.btn')} aria-label={t('talk.btn')} disabled={conn !== 'live'} data-talk-start onclick={talkPress}><Icon name="talk" size="s" /><span class="action-label">{t('talk.title')}</span></button>
        {:else}<button class="send primary composer-send" class:queueing={queueLook} class:no-draft={noDraft} onmousedown={(e) => e.preventDefault()} onclick={send} disabled={draftState.sending || !!draftState.waits || draftState.readingImages > 0 || !!noFit || (conn !== 'live' && !draftState.files.length && (!!draftState.editing || (queueing && !inboxBot))) || noDraft} title={sendLabel} aria-label={sendLabel}><Icon name={draftState.sending || draftState.waits ? 'refresh' : draftState.editing ? 'edit' : queueLook ? 'plus' : 'send'} size="s" /><span class="action-label">{sendLabel}</span></button>{/if}
      </div>
    </div>
    <!-- "Enter — send" follows what the key does (`touch()` in `keydown`, as in SimpleChat): under a finger Enter makes a new
         line, on a tablet as on a phone; the hint of the commands stays wherever the window is wide enough for it -->
    {#if !phone()}<div class="composer-hint"><span>{t('cmp.commandsHint')}</span>{#if !touch()}<span>{t('cmp.enterHint')}</span>{/if}</div>{/if}
  </div>
  {/if}
  {#if agentOpen !== null}{@const its = adapterAt(work.subs.get(agentOpen)?.seq ?? Infinity)}<SubagentPane id={agentOpen} {work} now={secNow} {project} covers={!agentDocked} canRead={canTail} {stopping} label={(n) => its.toolLabel(n)} summary={(n, i) => its.toolSummary(n, i)} at={here} onpick={showAgent} onstop={stopSub} onstopbg={stopBg} onwhere={agentWhere} onclose={closeAgent} />{/if}
</div>

<style>
  .chat { display: flex; flex-direction: column; height: 100%; min-height: 0; gap: 6px; }
  /* the change of the engine — a line across the feed, each engine whole on its line while it fits one; the words over the field are two lines at the most, opened
     whole by a touch (lib/unfold.ts), and in a narrow composer — two presses to 440 px, one to 339 — the word "Cancel" is its mark and the picture of the engine
     goes: the words name it */
  .m.sys.eng-moved { align-self: stretch; max-width: 100%; gap: 10px; font-size: 12px; color: var(--fg-2); }
  .m.sys.eng-moved::before, .m.sys.eng-moved::after { content: ''; flex: 1 1 12px; min-width: 12px; height: 1px; background: var(--line-2); }
  .eng-moved .em { min-width: 0; text-align: center; line-height: 1.5; } .eng-moved .side { display: inline-block; max-width: 100%; }
  .eng-moved .side :global(svg.i) { display: inline-block; vertical-align: -2px; }
  details.m.pnote.eng-recap { align-self: center; max-width: 100%; } .eng-recap .show { color: var(--accent-text, var(--accent)); } .eng-recap[open] .show { display: none; }
  .composer-notice.eng-next { color: var(--fg-1); background: var(--accent-soft); line-height: 1.4; }
  .eng-next > span { display: -webkit-box; -webkit-box-orient: vertical; -webkit-line-clamp: 2; line-clamp: 2; overflow: hidden; } .eng-next > span:global([role="button"]) { cursor: pointer; }
  .eng-next > span:global([aria-expanded="true"]) { display: block; -webkit-line-clamp: none; line-clamp: none; max-height: 5.6em; max-height: 4lh; overflow-y: auto; overscroll-behavior: contain; --unfolded: 1; }
  .eng-next b { font-weight: inherit; } .eng-next .cross { display: none; font-size: 15px; line-height: 1; }
  .mk-from { display: inline-flex; align-items: center; gap: 3px; flex: none; color: var(--fg-3); }
  @container composer (max-width: 440px) { .mk-from, .eng-next.two-acts .w, .eng-next.two-acts > :global(svg) { display: none; } .eng-next.two-acts .cross { display: inline; } }
  @container composer (max-width: 339px) { .eng-next .w, .eng-next > :global(svg) { display: none; } .eng-next .cross { display: inline; } }
  /* a retired engine's conversation: one line where the composer was */
  .chat-composer.retired { flex-direction: row; align-items: flex-start; gap: 8px; font-size: 13px; line-height: 1.45; color: var(--fg-2); overflow-wrap: anywhere; }
  .chat-composer.retired > span { flex: 1; min-width: 0; }
  .chat-composer.retired:has(> button) { align-items: center; } .chat-composer.retired > button { flex: none; }
  .log { flex: 1; min-height: 0; overflow: auto; overflow-anchor: none; display: flex; flex-direction: column; gap: 10px; padding: 4px 2px; }
  .m { max-width: 76%; border-radius: var(--r-3); padding: 9px 13px; line-height: 1.5; font-size: 13.5px; background: var(--bg-3); border: 1px solid var(--line-1); }
  .m.user { align-self: flex-end; background: var(--accent-soft); border-color: rgb(var(--accent-rgb) / .25); border-bottom-right-radius: 4px; }
  .m.agent { align-self: flex-start; border-bottom-left-radius: 4px; }
  /* overflow-wrap: an error or a note may carry words of a hundred characters without a space (metric names, URLs,
     paths) — they break anywhere instead of pushing the thread wider than a phone screen */
  .m.sys { align-self: center; background: transparent; border: 0; font-size: 11.5px; color: var(--fg-3); padding: 0 8px; display: flex; align-items: center; gap: 5px; overflow-wrap: anywhere; }
  .m.tool { align-self: stretch; max-width: 100%; width: 100%; padding: 0; background: var(--bg-4); font-size: 12.5px; }
  .m.tool summary { display: flex; align-items: center; gap: 8px; min-height: 30px; padding: 4px 10px; cursor: pointer; list-style: none; color: var(--fg-2); }
  .m.tool summary::-webkit-details-marker { display: none; }
  @media (pointer: coarse) { .m.tool > summary { position: relative; } .m.tool > summary::after { content: ''; position: absolute; inset: -6px 0; } .m.tool[open] > summary::after { bottom: 0; } }   /* (30 px to the eye, 42 to the finger) */
  .m.tool summary b { color: var(--fg-1); font-weight: 500; }
  .m.tool summary .mono { font-size: 12px; overflow: hidden; text-overflow: ellipsis; white-space: nowrap; flex: 1; }
  .m.tool.err { border-color: rgb(242 109 109 / .4); }
  .m.think { align-self: flex-start; font-size: 12.5px; color: var(--fg-3); background: transparent; border: 0; padding: 0 4px; max-width: 76%; }
  .m.think summary { cursor: pointer; list-style: none; } .m.think summary::-webkit-details-marker { display: none; }
  .m.think .txt { border-left: 2px solid var(--line-3); padding: 6px 10px; margin-top: 4px; }
  @media (pointer: coarse) { .m.think summary { position: relative; min-height: 24px; line-height: 24px; } .m.think summary::after { content: ''; position: absolute; inset: -10px -8px; } }
  /* flex-shrink 0: with overflow hidden the block otherwise shrinks to a strip when the journal of a short card overflows */
  .m.perm { align-self: stretch; flex-shrink: 0; max-width: 100%; border-color: var(--line-2); position: relative; overflow: hidden; padding-left: 15px; }
  .m.perm::before { content: ""; position: absolute; left: 0; top: 0; bottom: 0; width: 3px; background: var(--warn); }
  .m.perm.done { opacity: .55; } .m.perm.done::before { background: var(--fg-3); }
  /* ("Allowed on another device · 14:07" — the one thing in a card that is over which is still to be read) */
  .m.perm.done.else { opacity: 1; } .m.perm.done.else > :not(.elsewhere) { opacity: .55; }
  .elsewhere { display: flex; align-items: center; gap: 6px; margin-top: 7px; font-size: 13px; font-weight: 500; color: var(--ok-text, var(--ok)); overflow-wrap: anywhere; } .elsewhere.no { color: var(--fg-2); }
  .ph { font-weight: 600; margin-bottom: 6px; display: flex; align-items: center; gap: 6px; flex-wrap: wrap; min-width: 0; }
  .ph .chip.rule { max-width: 100%; overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }
  /* permission card buttons wrap: on the phone three buttons do not fit in a row, the third one went past the card edge */
  .pacts { gap: 6px; margin-top: 6px; flex-wrap: wrap; }
  /* Under a finger the buttons of a request — and the answers a question offers — are as low to the eye as the rows of the composer (on a
     card of the canvas three of them took 94 px of the feed's 163) and are pressed over 42 px: half of the gap between two rows belongs to
     each, so "Allow always" and "Deny" under it do not reach into one another. */
  @media (pointer: coarse) {
    .m.perm :is(.pacts, .opts) { gap: 10px 6px; }
    .m.perm .pacts { margin-top: 9px; }
    .m.perm :is(.pacts, .opts) button { position: relative; min-height: 32px !important; }
    .m.perm :is(.pacts, .opts) button::after { content: ''; position: absolute; inset: -6px 0; }   /* (from inside of the button's border: 5 px past it) */
  }
  .txt { white-space: pre-wrap; overflow-wrap: anywhere; line-height: 1.5; }
  .mono { font-family: var(--mono); font-size: 12px; }
  pre.mono { white-space: pre-wrap; overflow-wrap: anywhere; margin: 6px 0 0; max-height: 240px; overflow: auto; padding: 8px 10px; background: var(--bg-4); border-radius: var(--r-1); border: 1px solid var(--line-1); }
  .m.tool pre.mono { margin: 0; border: 0; border-top: 1px solid var(--line-1); border-radius: 0; }
  .res { color: var(--fg-2); }
  .badge { display: inline-flex; align-items: center; height: 20px; padding: 0 7px; border-radius: 999px; font-size: 11px; margin-left: auto; }
  .badge.ok { background: var(--ok-soft); color: var(--ok-text); border-color: transparent; } .badge.bad { background: var(--bad-soft); color: var(--bad-text); border-color: transparent; }
  summary { cursor: pointer; }
  .q { margin-top: 6px; }
  .opts { display: flex; flex-wrap: wrap; gap: 6px; margin: 6px 0; }
  .mini.active { background: var(--accent-soft); border-color: rgb(var(--accent-rgb) / .5); color: var(--accent); }
  .own { width: 100%; height: 28px; font-size: 12.5px; }
  .thumbs { display: flex; gap: 6px; flex-wrap: wrap; }
  .thumb { position: relative; }
  .thumb img { width: 56px; height: 56px; object-fit: cover; border-radius: 8px; border: 1px solid var(--line-2); }
  .thumb .x { position: absolute; top: -6px; right: -6px; width: 20px; height: 20px; padding: 0; border-radius: 50%; font-size: 12px; line-height: 1; }
  @media (pointer: coarse) { .thumb .x { min-width: 36px; min-height: 36px; } }
  .sm { font-size: 12px; }
  .popup { position: absolute; left: 6px; right: 6px; bottom: calc(100% + 6px); max-height: 300px; overflow: auto; background: var(--bg-2); border: 1px solid var(--line-2); border-radius: var(--r-2); box-shadow: var(--shadow-2, 0 12px 32px rgb(0 0 0 / .35)); padding: 4px; z-index: 5; display: flex; flex-direction: column; }
  .popup .pk { font-size: 11px; padding: 4px 8px; }
  .popup .pi { display: grid; grid-template-columns: auto auto 1fr; align-items: baseline; gap: 8px; text-align: left; height: auto; min-height: 28px; padding: 4px 8px; border: 0; background: transparent; border-radius: var(--r-1); color: var(--fg-1); }
  .popup .pi.sel, .popup .pi:hover { background: var(--accent-soft); }
  .popup .pn { font-size: 12.5px; white-space: nowrap; } .popup .ph { font-size: 11.5px; white-space: nowrap; }
  .popup .pd { font-size: 11.5px; overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }
  .ring { width: 14px; height: 14px; border-radius: 50%; flex: none; background: conic-gradient(var(--accent) calc(var(--p) * 1%), var(--line-3) 0); -webkit-mask: radial-gradient(circle at center, transparent 4px, #000 4.5px); mask: radial-gradient(circle at center, transparent 4px, #000 4.5px); }
  .ctx.warn .ring { background: conic-gradient(var(--warn) calc(var(--p) * 1%), var(--line-3) 0); }
  .m.cmd { align-self: stretch; max-width: 100%; background: var(--bg-4); padding: 8px 12px; }
  .m.cmd .ph { font-size: 11.5px; font-weight: 500; margin-bottom: 4px; }
  .m.cmd .out { max-height: 360px; overflow: auto; font-size: 12.5px; }
  /* an answer with a table, code, headings or a list — the full width of the journal */
  .m.agent.wide { max-width: 100%; align-self: stretch; }
  .m:is(.agent.live, .said) .caret { display: inline-block; width: 2px; height: 1em; margin-left: 2px; vertical-align: text-bottom; background: var(--accent); animation: blink 1s steps(2) infinite; }
  .m.typing { display: inline-flex; gap: 4px; padding: 10px 14px; }
  .m.typing span { width: 6px; height: 6px; border-radius: 50%; background: var(--fg-3); animation: blink 1.2s infinite ease-in-out; }
  .m.typing span:nth-child(2) { animation-delay: .2s; } .m.typing span:nth-child(3) { animation-delay: .4s; }
  @keyframes blink { 0%, 80%, 100% { opacity: .25; transform: translateY(0); } 40% { opacity: 1; transform: translateY(-2px); } }
  .badge.run { background: var(--accent-soft); color: var(--accent-text); gap: 5px; }
  .spin { width: 10px; height: 10px; border-radius: 50%; border: 2px solid currentColor; border-right-color: transparent; animation: spin .8s linear infinite; display: inline-block; }
  @keyframes spin { to { transform: rotate(360deg); } }
  .m.sys.turn { flex-wrap: wrap; }
  /* the engine's own words: an error of any length in the lines of the feed, a long one opened in place */
  .m.sys.engine > span { min-width: 0; } .m.sys.engine > :global(svg.i) { flex: none; }
  .m.sys.engine.bad { color: var(--bad); }
  details.m.sys.engine { display: block; }
  details.m.sys.engine > summary { cursor: pointer; list-style: none; } details.m.sys.engine > summary::-webkit-details-marker { display: none; }
  details.m.sys.engine > summary :global(svg.i) { display: inline-block; vertical-align: -2px; }
  details.m.sys.engine .more { font-weight: 600; } details.m.sys.engine[open] .more { display: none; }
  .skills-err { padding: 8px 10px; overflow-wrap: anywhere; }
  .m.sys .rep { margin-left: 2px; padding: 0 6px; border-radius: 999px; border: 1px solid var(--line-1); font-variant-numeric: tabular-nums; }
  /* background task note (<task-notification>): a full-width block — the title as a line, the output below it with wrapping */
  .m.sys.task.note { display: block; align-self: stretch; max-width: 100%; padding: 6px 10px; border: 1px solid var(--line-1); border-radius: var(--r-2); background: var(--bg-3); }
  .m.sys.task.note summary { cursor: pointer; list-style: none; line-height: 1.45; }
  .m.sys.task.note summary::-webkit-details-marker { display: none; }
  .m.sys.task.note pre.res { margin: 6px 0 0; white-space: pre-wrap; word-break: break-word; overflow-wrap: anywhere; max-height: 240px; overflow: auto; font-size: 11.5px; }
  .m.sys.task:not(.note) { flex-wrap: wrap; justify-content: center; text-align: center; }
  /* The skills popup above the composer. Its class is the one it shared with the "Mode and effort" popup; that form is
     ModePanel.svelte now and has styles of its own. */
  .modes { position: absolute; left: 6px; bottom: calc(100% + 6px); width: min(460px, calc(100% - 12px)); max-height: calc(100vh - 130px - var(--sat) - var(--sab)); overflow: auto; background: var(--bg-2); border: 1px solid var(--line-2); border-radius: var(--r-2); box-shadow: var(--shadow-2, 0 12px 32px rgb(0 0 0 / .35)); padding: 6px; z-index: 6; display: flex; flex-direction: column; gap: 2px; }
  /* (`dvh` with `var()` under @supports, the `vh` twin above — app.css, before `.menu`) */
  @supports (height: 1dvh) { .modes { max-height: calc(100dvh - 130px - var(--sat) - var(--sab)); } }
  .modes .mh { display: flex; align-items: center; gap: 8px; padding: 4px 8px 6px; font-size: 12px; color: var(--fg-3); }
  .modes .mode { display: flex; align-items: center; gap: 10px; text-align: left; height: auto; padding: 8px 10px; border: 0; background: transparent; border-radius: var(--r-1); color: var(--fg-1); font-size: 13px; }
  .modes .mode:hover { background: var(--bg-3); }
  .modes .mi-t { display: flex; flex-direction: column; gap: 2px; flex: 1; min-width: 0; } .modes .mi-t .muted { font-size: 11.5px; line-height: 1.3; white-space: normal; overflow-wrap: anywhere; }
  .modes .mi-t b { white-space: normal; }
  .earlier { align-self: center; height: 26px; padding: 0 12px; border-radius: 999px; font-size: 12px; color: var(--fg-3); background: var(--bg-3); border: 1px solid var(--line-1); }
  .earlier:hover { color: var(--fg-1); }
  .jump { align-self: center; flex: none; z-index: 4; height: 28px; padding: 0 12px; border-radius: 999px; font-size: 12px; background: var(--accent); color: var(--accent-fg); border: 0; box-shadow: var(--shadow-2, 0 6px 18px rgb(0 0 0 / .35)); }
  .chat { position: relative; }
  /* A low screen: the feed on the left the whole height; the composer — with the queue, the bot's inbox, the notices and the errors
     of the field, all inside it — is the column on the right, at the bottom while it fits; higher than the column, it scrolls by
     itself (`fullness`: only then — a box that scrolls would cut the pop-ups above it), its parts do not shrink, and the feed does
     not give way. It stays a child of the block, as on a high screen. The strip of background tasks is in the column too, over the
     queue (over the feed it took 37–60 px of it). */
  .chat[data-side-lower] { display: grid; grid-template-columns: minmax(0, 1fr) clamp(300px, 45%, 420px); grid-template-rows: auto minmax(0, 1fr); gap: 0 10px; }
  .chat[data-side-lower] > .cached-mark { grid-column: 1; grid-row: 1; margin-bottom: 6px; }
  .chat[data-side-lower] > .log { grid-column: 1; grid-row: 2; }
  /* …one line there: the task's words give way (ellipsis), the whole of them in its title */
  .chat[data-side-lower] > .chat-composer > .tasks { padding: 0 2px; border: 0; background: none; flex-wrap: nowrap; min-width: 0; }
  .chat[data-side-lower] > .chat-composer > .tasks > :global(.chip.task) { flex: 0 1 auto; min-width: 0; }
  .chat[data-side-lower] > .chat-composer > .tasks :global(.chip.task .ell) { min-width: 0; }
  .chat[data-side-lower] > .chat-composer > .tasks > .muted { flex: none; }
  /* …and what the pane draws over the feed (`lead`: a worker's strip, the lines of the section of bots) — at the column's top */
  .side-lead { display: flex; flex-direction: column; gap: 4px; min-width: 0; }
  .side-lead > :global(*) { margin: 0; }
  /* "↓ N new" over the end of the feed, not under it */
  .chat[data-side-lower] > .jump { grid-column: 1; grid-row: 2; align-self: end; justify-self: center; margin-bottom: 8px; }
  .chat[data-side-lower] > .chat-composer { grid-column: 2; grid-row: 1 / -1; align-self: end; min-height: 0; max-height: 100%; }
  .chat[data-side-lower] > .chat-composer > * { flex-shrink: 0; }
  .chat[data-side-lower] > .chat-composer.overfull { overflow: hidden auto; overscroll-behavior: contain; }
  /* …but not while a list over the field is open (the commands, the skills): the column does not cut it. What the column holds then
     overflows it upwards, the field staying at its bottom in view; the list stands over the field (`fitAbove`). Not tied to `overfull`:
     packed to the end, the column is not full by its measure */
  .chat[data-side-lower] > .chat-composer:has(> .popup, > .skills-pop) { overflow: visible; justify-content: flex-end; }
  /* the row of the composer in the column wraps as the container rules of app.css say, as anywhere (a busy agent's row with a draft in a
     column narrower than 326 px). With a keyboard open (`data-kbd`, App.svelte) some 160 px are seen and a second row cut "Stop" and
     "Queue": one row there, the labels hidden and the gaps small as on a phone upright, the model giving way. (A rule of its own that
     wrapped the row in the column was taken out: the container rules wrap what does not fit, the rest fits in one row) */
  :global(html[data-kbd]) .chat[data-side-lower] .composer-toolbar { flex-wrap: nowrap; }
  :global(html[data-kbd]) .chat[data-side-lower] .composer-controls { flex: 1 1 0; }
  /* workspace bots: the bot's own tools and the events about its workers are lines of the feed — at the left edge, without a
     bubble; the quiet tools smaller. A worker's name opens its conversation; the summary of an event is folded under it. */
  .m.bot-event { align-self: stretch; max-width: 100%; min-width: 0; display: flex; align-items: center; gap: 8px; padding: 2px 4px; border: 0; border-radius: 0; background: transparent; font-size: 13px; line-height: 1.45; color: var(--fg-3); overflow-wrap: anywhere; }
  .m.bot-event > span, .m.bot-event > summary > span { min-width: 0; }
  .m.bot-event b { color: var(--fg-2); font-weight: 500; }
  .m.bot-event.unsaid { align-items: flex-start; overflow-wrap: anywhere; } .m.bot-event.unsaid :global(svg.i) { margin-top: 2px; } .m.bot-event.unsaid b { color: var(--fg-1); }
  .m.bot-event.quiet { font-size: 12px; }
  .m.bot-event .q { color: var(--fg-2); }
  .m.bot-event .w-link { display: inline; height: auto; min-height: 0; padding: 0 1px; border: 0; border-radius: 3px; background: transparent; color: var(--fg-1); font: inherit; font-family: var(--mono); font-size: .95em; font-weight: 500; text-align: left; white-space: normal; overflow-wrap: anywhere; text-decoration: underline dotted rgb(var(--accent-rgb) / .7); text-underline-offset: 3px; }
  .m.bot-event .w-link:hover { color: var(--accent); }
  /* a conversation's title is the owner's words, not a worker's slug: the text's own font */
  .m.bot-event .w-link.conv { font-family: inherit; font-size: inherit; }
  /* the head of a bot's message: its portrait and name */
  .m.user .from-bot-head { gap: 6px; flex-wrap: wrap; color: var(--fg-2); }
  /* …and its bubble: where the owner's stand, on the neutral surface of the chat's other blocks, not the owner's accent */
  .m.user.from-bot { background: var(--bg-3); border-color: var(--line-1); }
  .m.user .from-bot-head b { font-weight: 600; color: var(--fg-1); min-width: 0; overflow-wrap: anywhere; }
  details.m.bot-event { display: block; }
  details.m.bot-event > summary { display: flex; align-items: center; gap: 8px; cursor: pointer; list-style: none; }
  details.m.bot-event > summary::-webkit-details-marker { display: none; }
  .m.bot-event :global(svg.i) { flex: none; }
  .m.bot-event.start > :global(svg.i) { color: var(--accent); }
  .m.bot-event.ok > summary > :global(svg.i) { color: var(--ok); }
  .m.bot-event.warn > summary > :global(svg.i) { color: var(--warn); }
  .m.bot-event.bad > summary > :global(svg.i) { color: var(--bad); }
  .m.bot-event.acc > summary > :global(svg.i) { color: var(--accent); }
  .m.bot-event.held > :global(svg.i) { color: var(--warn); }
  /* a line about a bot's task: its mark in the accent, a task done in green; the title as the owner reads a bot's words */
  .m.bot-event.item-ev > :global(svg.i) { color: var(--accent); }
  .m.bot-event.item-ev.done > :global(svg.i) { color: var(--ok); }
  .m.bot-event.item-ev.asked > :global(svg.i) { color: var(--warn); }
  /* a wait and its wake: the colour of what waits for an event */
  .m.bot-event.item-ev[data-item-op^="wait_"] > :global(svg.i), .m.bot-event.wake > summary > :global(svg.i) { color: var(--info-text, var(--info)); }
  /* the task's title of a line that opens its card: the line's own words, underlined as a link */
  .m.bot-event .w-link.it-t { font-family: inherit; font-size: inherit; color: var(--fg-2); }
  /* the owner's answer to a question of the bot: the owner's bubble, which task and which question over the answer itself */
  .m.user.item-answer .sk { gap: 6px; flex-wrap: wrap; color: var(--fg-2); }
  .m.user.item-answer .sk b { font-weight: 600; color: var(--fg-1); overflow-wrap: anywhere; }
  .m.user.item-answer .ia-q { margin: 2px 0 4px; padding-left: 8px; border-left: 2px solid rgb(var(--accent-rgb) / .35); font-size: 12.5px; color: var(--fg-2); overflow-wrap: anywhere; }
  /* what the platform added for the bot at the end of a message: folded under it, the text as it is */
  details.m.pnote { align-self: flex-end; max-width: 76%; min-width: 0; padding: 2px 8px; border: 0; background: transparent; font-size: 11.5px; color: var(--fg-3); }
  details.m.pnote > summary { display: inline-flex; align-items: center; gap: 5px; cursor: pointer; list-style: none; }
  details.m.pnote > summary::-webkit-details-marker { display: none; }
  details.m.pnote pre { margin: 4px 0 0; padding: 6px 9px; border: 1px solid var(--line-1); border-radius: var(--r-2); background: var(--bg-2); white-space: pre-wrap; overflow-wrap: anywhere; word-break: break-word; max-height: 260px; overflow: auto; font-size: 11.5px; line-height: 1.45; color: var(--fg-2); }
  .m.bot-event .it-t { color: var(--fg-2); font-weight: 500; }
  /* a request of the bot — what it asked and the host's word, wrapping; the bot's text in a line of its own under them, cut with an
     ellipsis (a long word too), whole when the line is opened */
  .m.bot-event.req-ev, details.m.bot-event.req-ev > summary { flex-wrap: wrap; row-gap: 0; }
  /* (a line that wraps keeps its mark at its first line, as a line of one does — on a phone 'Asked to open a chat — opened "…"; the
     task has moved there' is two lines, and the mark stood at the second: in the middle of the first line, 14 px in a line of 1.45) */
  .m.bot-event.req-ev, details.m.bot-event.req-ev > summary { align-items: flex-start; }
  .m.bot-event.req-ev > :global(svg.i), details.m.bot-event.req-ev > summary > :global(svg.i) { margin-top: calc((1.45em - 14px) / 2); }
  .m.bot-event.req-ev .rq-head { flex: 1 1 0; min-width: 0; }
  .m.bot-event.req-ev .rq-t { flex: 1 0 100%; min-width: 0; padding-left: 22px; overflow: hidden; text-overflow: ellipsis; white-space: nowrap; color: var(--fg-2); }
  .m.bot-event.req-ev .rq-full { white-space: pre-wrap; overflow-wrap: anywhere; }
  /* (the name the bot gave — one line in the line of the request, cut with an ellipsis whatever its length) */
  .m.bot-event.req-ev .rq-name { display: inline-block; max-width: 100%; overflow: hidden; text-overflow: ellipsis; white-space: nowrap; vertical-align: top; color: var(--fg-2); }
  .m.bot-event.req-ev.ok > :global(svg.i), .m.bot-event.req-ev.ok > summary > :global(svg.i) { color: var(--ok); }
  .m.bot-event.req-ev.warn > :global(svg.i), .m.bot-event.req-ev.warn > summary > :global(svg.i) { color: var(--warn); }
  .m.bot-event.req-ev.warn .rq-out { color: var(--warn-text, var(--warn)); }
  .m.bot-event .ext { color: var(--accent); overflow-wrap: anywhere; }
  .m.bot-event .addr { font-size: 11px; color: var(--fg-3); overflow-wrap: anywhere; }
  .m.bot-event .ev-text { margin: 6px 0 4px 22px; padding: 4px 0 4px 12px; border-left: 2px solid var(--line-3); color: var(--fg-2); font-size: 13px; max-height: 360px; overflow: auto; white-space: pre-wrap; }
  .m.bot-event .ev-text:has(:global(*)) { white-space: normal; }
  @media (max-width: 599px) {
    .m { max-width: 92%; }

  }
</style>
