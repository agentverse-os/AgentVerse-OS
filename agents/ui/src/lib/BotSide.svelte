<!-- A view of a bot: "Work" (BotWork.svelte) — what the bot thinks with, its conversations, its tasks, its workers, the day's spend,
     and a task's card; "Memory" — everything the bot reads, then what happens to it; "Settings" — the same form as creation. Each is
     a view of the bot in its section (Bots.svelte): a panel beside the conversation while it fits, else a tab of the row under the
     bot's head that opens in the main area — a phone's too; the section draws the title and the buttons of a panel. What a view
     reads and keeps is the bot's one reader (botRead.svelte.ts), the same for every view of it. At the top of "Work" and of "Memory"
     stands the bot's portrait — not over a task's card, and not in "Work" while "Memory" is on the screen too (`portrait`, the
     section's word). "Bot" is one scroll: the map "What the bot reads" — every source in the order the chat starts with it, each a
     block of one shape (what it is for, who writes it, when it is read, its size against its limit, its share of the start text,
     whether the chat runs on this very text), the three texts editable with their history, the rest view only; "Show it whole" — the
     start text itself; then "Chronicle" ("Now" and "Workers" live on "Work" now). The options of the memory stand in the headers of
     their blocks, the same switches as in "Settings → Memory and sleep". Everything comes from "bot context" (botContext.ts), the
     tasks from the service's copy (botItems.ts). A bot has several conversations: the view is about the one open in the section
     (`thread` — its session; null — the common chat) and says which under the portrait; the texts, the memory, the diary and the
     limits are the bot's own, the same whichever conversation is shown. -->
<script lang="ts">
  import { untrack } from 'svelte';
  import { data, ui, msg, when, botStateText, engineTitle } from './state.svelte';
  import { api, agents, type Bot } from './api';
  import { botCtx, memoryOptions, botAccess, chronicle, isText, type PanelContext, type Source, type SourceKey, type TextKey, type BotMemoryOptions, type BotAccess, type Proposal, type HistEntry, type SleepLeft, type ConvItem, type ConvSource, type ThreadView } from './botContext';
  import { toast } from './toast.svelte';
  import { t, tn } from './i18n';
  import { srcColor, stamp, dayTime, dayShort, chars, lineDiff, hm, flushNums } from './botPanel';
  import Icon from './Icon.svelte';
  import BotForm from './BotForm.svelte';
  import BotAvatar from './BotAvatar.svelte';
  import BotFold from './BotFold.svelte';
  import BotHistory from './BotHistory.svelte';
  import BotChronicle from './BotChronicle.svelte';
  import BotLine from './BotLine.svelte';
  import BotConversations from './BotConversations.svelte';
  import BotWork from './BotWork.svelte';
  import type { BotRead } from './botRead.svelte';
  let { bot, tab, reader: rd, thread = null, portrait = true }: { bot: Bot; tab: 'work' | 'memory' | 'settings'; reader: BotRead; thread?: string | null; portrait?: boolean } = $props();
  const uid = $props.id();
  // ---- what the bot's views read and keep — "bot context", the texts as typed, what is open — is one object for all of them
  // (botRead.svelte.ts): a view that moves between the main area and a panel keeps it, and one read serves "Work" and "Memory"
  const cx = $derived(rd.cx);
  const dirtyOf = (k: TextKey) => rd.dirtyOf(k);
  /** a read begun after the owner's own action, for the conversation read last */
  const reread = () => rd.load(rd.thread, true, true);

  const running = $derived(data.project(bot.workspace)?.status === 'running');
  const st = $derived(data.botStatus(bot));
  const opts = $derived<BotMemoryOptions>(memoryOptions(bot.memory ?? cx?.options));
  const mode = $derived(cx?.bot.mode ?? bot.mode);
  // ---- the conversation the panel is about: the one the answer names. While another is being read — or could not be: it
  // was closed meanwhile, and the service says so — the panel still shows the one before, and says which
  const shown = $derived(cx?.threads.find(x => x.shown) ?? null);
  const several = $derived((cx?.threads.length ?? 0) > 1);
  const shownName = $derived(!shown ? '' : shown.common ? t('bots.chat') : shown.title || (shown.created_at ? t('bots.th.untitled', { when: when(shown.created_at) }) : '—'));
  /** the conversation asked for is not the one shown: the answer is on its way, or it was refused */
  const behind = $derived(!!shown && (shown.common ? null : shown.session) !== thread);
  /** another conversation is chosen on the panel: it opens in the section, and the panel follows it */
  function showThread(x: ThreadView) { ui.botSel = bot.id; ui.botSub = x.common ? 'chat' : x.session; }
  /** a task's card is open on "Work" (all it may need is read first: Svelte 5.57 keeps what a derived value last read) */
  const cardOpen = $derived.by(() => { const o = ui.botItem; const id = bot.id; const tb = tab; return tb === 'work' && !!o && o.bot === id; });
  async function save(k: TextKey) {
    if (rd.saving) return; rd.saving = k; rd.saveErr = {};
    try { const r = await botCtx.putText(bot.id, k, rd.text[k]); rd.base[k] = r.text; rd.text[k] = r.text; toast(t('bots.memSaved')); void reread(); }
    catch (e) { rd.saveErr = { [k]: msg(e) }; }
    finally { rd.saving = ''; }
  }
  /** "undo" of the line written about the owner: the text before that change */
  async function undo(e: HistEntry) {
    rd.busy = 'undo';
    try { await botCtx.restore(bot.id, e, 'before'); toast(t('bp.hist.backDone')); await reread(); } catch (err) { toast(msg(err), 'bad'); } finally { rd.busy = ''; }
  }
  async function setOpt(patch: Partial<BotMemoryOptions>) {
    const next = { ...opts, ...patch };
    data.bots = data.bots.map(x => (x.id === bot.id ? { ...x, memory: next } : x));
    // only the option switched goes out (the service lays it over the record): a change made meanwhile in "Settings" or on
    // another device stays as it is
    try { const b = await agents.botUpdate(bot.id, { memory: patch }); data.bots = data.bots.map(x => (x.id === b.id ? b : x)); void reread(); }
    catch (e) { toast(msg(e), 'bad'); void data.loadBots(); }
  }
  // ---- "Workspace conversations": the scope, the write switch and the ticks are the field `access` of the bot record,
  // saved at once through the same call as the memory options (only the field changed; `selected` goes whole). The block
  // shows the change before the answer; on a refusal it goes back to what it was and says the service's words under its
  // controls
  const convOf = () => cx?.sources.find(x => x.key === 'conversations')?.conv ?? null;
  async function setAccess(patch: Partial<BotAccess>) {
    const c = convOf(); if (!c || rd.convBusy) return;
    const was = { access: { ...c.access }, visible: c.visible, ticked: c.items.filter(x => x.selected).map(x => x.id), record: bot.access };
    if (patch.conversations) c.access.conversations = patch.conversations;
    if (patch.write != null) c.access.write = patch.write;
    if (patch.selected) { const on = new Set(patch.selected); for (const x of c.items) x.selected = on.has(x.id); }
    // how many it sees, until the service says: all; the ticks sent; on a switch to the white list — those it has
    if (c.access.conversations === 'all') c.visible = c.total;
    else if (patch.selected) c.visible = patch.selected.length;
    else if (patch.conversations) c.visible = nextSelected(c, true, []).length;
    const next = { ...botAccess(bot.access), ...patch };
    data.bots = data.bots.map(x => (x.id === bot.id ? { ...x, access: next } : x));
    rd.convBusy = true; rd.convErr = '';
    try { const b = await agents.botUpdate(bot.id, { access: patch }); data.bots = data.bots.map(x => (x.id === b.id ? b : x)); void reread(); }
    catch (e) {
      const back = convOf();
      if (back) { back.access = was.access; back.visible = was.visible; const on = new Set(was.ticked); for (const x of back.items) x.selected = on.has(x.id); }
      data.bots = data.bots.map(x => (x.id === bot.id ? { ...x, access: was.record } : x));
      rd.convErr = msg(e);
    } finally { rd.convBusy = false; }
  }
  /** The most conversations a save names — the service's list is cut there too */
  const CONV_MAX = 500;
  /** The ticked ids after ticking (`on`) or clearing `ids`: those of the list, in its order, and — only when the list is cut
   *  at 500 (`total` is more than it has) — the record's ticks it does not show, kept as they are. A complete list has every
   *  conversation there is: an id it lacks is of one gone since, and is not sent again. Never more than 500, the list's own
   *  first. */
  function nextSelected(c: ConvSource, on: boolean, ids: string[]): string[] {
    const set = new Set(c.items.filter(x => x.selected).map(x => x.id));
    for (const id of ids) { if (on) set.add(id); else set.delete(id); }
    const shown = new Set(c.items.map(x => x.id));
    const kept = c.total > c.items.length ? botAccess(bot.access).selected.filter(id => !shown.has(id)) : [];
    return [...c.items.filter(x => set.has(x.id)).map(x => x.id), ...kept].slice(0, CONV_MAX);
  }
  function tick(x: ConvItem) { const c = convOf(); if (!c) return; void setAccess({ selected: nextSelected(c, !x.selected, [x.id]) }); }
  function bulk(on: boolean, ids: string[]) { const c = convOf(); if (!c) return; void setAccess({ selected: nextSelected(c, on, ids) }); }
  /** The owner's decision on a proposal. A held entry: the card goes at once and the panel is read anew; a refusal
   *  (the entry does not fit the limit, it was decided elsewhere) stays in the card in the service's words */
  async function decide(p: Proposal, accept: boolean) {
    rd.busy = p.id; rd.decideErr = null;
    try {
      await botCtx.decide(bot.id, p.id, accept);
      if (p.held && cx) cx.proposals = cx.proposals.filter(x => x.id !== p.id);
      await reread();
    } catch (e) { if (p.held) rd.decideErr = { id: p.id, text: msg(e) }; else toast(msg(e), 'bad'); } finally { rd.busy = ''; }
  }
  /** "Sort out now": one call of a model, up to a few minutes — the button waits; a refusal (the chat is busy, the day
   *  budget is used up, a result already waits) stays under it in the service's words */
  async function sleepNow() {
    rd.busy = 'sleep'; rd.sleepErr = '';
    try { const r = await botCtx.sleepNow(bot.id); toast(r.line || t('bp.sw.sleepDone')); await reread(); } catch (e) { rd.sleepErr = msg(e); } finally { rd.busy = ''; }
  }
  /** What a sleep left out of the model's answer, in the owner's words: how many, and of which kind */
  function leftOut(l: SleepLeft): string {
    const parts = [l.cap ? t('bp.sw.leftCap', { n: l.cap }) : '', l.full ? t('bp.sw.leftFull', { n: l.full }) : '', l.rule ? t('bp.sw.leftRule', { n: l.rule }) : '', l.proposals ? t('bp.sw.leftProp', { n: l.proposals }) : '', l.screened ? t('bp.sw.leftScreened', { n: l.screened }) : ''];
    return t('bp.sw.leftOut', { parts: parts.filter(Boolean).join(', ') });
  }
  async function sleepDecide(accept: boolean) {
    rd.busy = 'sleep';
    try { await botCtx.sleepDecide(bot.id, accept); await reread(); } catch (e) { toast(msg(e), 'bad'); } finally { rd.busy = ''; }
  }
  async function toggleDay(day: string) {
    rd.openDay[day] = !rd.openDay[day];
    if (rd.openDay[day] && !rd.dayLines[day]) { try { rd.dayLines = { ...rd.dayLines, [day]: await botCtx.diaryDay(bot.id, day) }; } catch (e) { toast(msg(e), 'bad'); } }
  }
  /** "Earlier" of the chronicle: the next day of the diary before what is shown */
  async function earlier() {
    rd.olderLoading = true;
    try {
      const days = rd.olderDays ?? (await botCtx.diaryDays(bot.id)).map(d => d.day);
      const shown = new Set([...(cx?.diary_tail ?? []), ...rd.older].map(l => l.day));
      const oldest = [...shown].sort()[0] ?? '9999';
      const next = days.filter(d => d < oldest).sort().reverse()[0];
      rd.olderDays = days;
      if (next) rd.older = [...(await botCtx.diaryDay(bot.id, next)), ...rd.older];
    } catch (e) { toast(msg(e), 'bad'); }
    finally { rd.olderLoading = false; }
  }
  function whenAhead(ts: number): string {
    const d = new Date(ts * 1000), now = new Date(), tomorrow = new Date(now.getTime() + 86400e3);
    const day = d.toDateString() === now.toDateString() ? t('bp.today') : d.toDateString() === tomorrow.toDateString() ? t('bp.tomorrow') : dayShort(d.toISOString().slice(0, 10));
    return t('bp.dayAt', { day, time: hm(ts) });
  }
  function openWorker(id: string) { ui.botSel = bot.id; ui.botSub = id; ui.showBotView('chat'); if (ui.isPhone) ui.botView = 'chat'; }
  /** a conversation of the workspace the bot wrote to or stopped (the diary names it by its full id): it is not the bot's,
   *  so it opens in "Workspaces" */
  const sessionOf = (id: string) => data.project(bot.workspace)?.sessions?.find(s => s.id === id) ?? null;
  function openConv(id: string) { const s = sessionOf(id); if (!s) return; ui.goto({ project: bot.workspace, kind: 'session', id: s.id }); }
  /** a conversation of the bot named on "Work" (a task's): it opens in the section, in the main area */
  function openThread(sub: string) { ui.botSel = bot.id; ui.botSub = sub; ui.showBotView('chat'); if (ui.isPhone) ui.botView = 'chat'; }
  function saved(b: Bot) { data.bots = data.bots.map(x => (x.id === b.id ? b : x)); toast(t('bots.saved')); void data.loadBots(); }

  // ---- the map. Its places: what AgentVerse OS and the owner put at the start of a chat, what the engine brings there, what
  // is read at the start of every turn (the note of the tasks), what the bot reads on request. A source the panel does not
  // know (a newer adapter's) has no place: it is not drawn, and not counted either
  const GROUP: Record<SourceKey, 'ours' | 'engine' | 'turn' | 'demand'> = { identity: 'ours', soul: 'ours', owner: 'ours', memory: 'ours', rules: 'ours', abilities: 'ours', project: 'engine', servers: 'engine', diary: 'demand', conversations: 'demand', items: 'turn', recap: 'ours', rooms: 'turn', voice: 'demand' };
  const PLACES = ['ours', 'engine', 'turn', 'demand'] as const;
  /** how the shown chat came by the start text it runs on, by the reason the adapter gives */
  const START_WORDS: Record<string, string> = { compaction: 'bp.start.runningCompact', engine_switched: 'bp.start.runningEngine', new_conversation: 'bp.start.runningNew' };
  const sources = $derived((cx?.sources ?? []).filter(s => !!GROUP[s.key]));
  const cvSrc = $derived(sources.find(x => x.key === 'conversations') ?? null);
  const cv = $derived(cvSrc?.conv ?? null);
  const cvForce = $derived(cvSrc ? force(cvSrc) : null);
  /** what is read on request: whole sources (the diary) and the instruction files under the chat's directory */
  const demandN = $derived(sources.filter(s => s.read === 'demand').length + sources.reduce((a, s) => a + s.project.filter(f => f.read === 'demand').length, 0));
  const turnN = $derived(sources.filter(s => s.read === 'turn').length);
  const mapSummary = $derived(`${tn('bp.map.n', sources.length)}${turnN ? ` · ${t('bp.map.turn', { n: turnN })}` : ''}${demandN ? ` · ${t('bp.map.demand', { n: demandN })}` : ''}`);
  const chronEvents = $derived(cx ? chronicle([...rd.older, ...cx.diary_tail], cx.history_tail) : []);
  const chronMore = $derived(rd.olderDays == null ? (cx?.diary_tail.length ?? 0) > 0 : rd.olderDays.some(d => d < ([...[...(cx?.diary_tail ?? []), ...rd.older].map(l => l.day)].sort()[0] ?? '')));
  const lastOf = (k: TextKey) => cx?.history_tail.filter(e => e.file === k).sort((a, b) => b.ts - a.ts)[0] ?? null;
  /** the line written about the owner today, from the owner's words: shown with "undo" */
  const ownerToday = $derived(cx?.history_tail.filter(e => e.file === 'owner' && e.by === 'bot' && e.op === 'remember' && new Date(e.ts * 1000).toDateString() === new Date().toDateString()).sort((a, b) => b.ts - a.ts)[0] ?? null);
  const say = (s: Source) => (s.key === 'recap' ? t(s.told?.why === 'back' ? 'bp.say.recapPart' : s.told?.why === 'engine' ? 'bp.say.recap' : s.told?.why === 'account' ? 'bp.say.recapAccount' : 'bp.say.recapLost', { engine: engineTitle(s.told?.agent || cx?.bot.engine || 'claude') }) : s.key === 'servers' && mode === 'full' ? t('bp.say.serversFull') : s.key === 'conversations' && s.conv?.access.conversations === 'selected' ? t('bp.say.conversationsSel') : t(`bp.say.${s.key}`));
  /** "written by the system", "written by you", "led by you and agents", … */
  const who = (s: Source) => (s.key === 'owner' && s.writer === 'bot' ? t('bp.who.botOwner') : s.writer === 'owner_agents' ? t('bp.who.ownerAgents') : t(`bp.who.${s.writer}`));
  /** "all · 15" or "3 of 15": how many conversations the bot sees */
  const convFigure = (c: ConvSource) => (c.access.conversations === 'all' ? t('bp.cv.allN', { n: c.total }) : t('bp.of', { n: c.visible, limit: c.total }));
  /** "the chat runs on this text", "in the chat — the version of …; the changes of … take effect …", … */
  function force(s: Source): { tone: 'ok' | 'warn' | 'info'; text: string } | null {
    const f = s.in_force;
    // the conversations: the adapter checks the choice and the write permission at every call, so both work at once; only
    // the sentence about writing in the bot's rules waits for a new chat or a compaction — that alone is said, and only
    // when the rule changed after the chat started
    if (s.key === 'conversations') return f.state === 'changed' ? { tone: 'info', text: t(s.conv?.access.write ? 'bp.force.convOn' : 'bp.force.convOff') } : null;
    switch (f.state) {
      case 'current': return { tone: 'ok', text: s.key === 'abilities' ? t('bp.force.abilities') : t('bp.force.current') };
      case 'changed': {
        if (s.key === 'abilities') return { tone: 'warn', text: t('bp.force.abilitiesChanged') };
        const since = f.since ? dayTime(f.since) : '—';
        const head = f.changed_at ? t('bp.force.changed', { since, changed: stamp(f.changed_at) }) : t('bp.force.changedNoDate', { since });
        const n = f.lines_after && f.lines_after > 1 ? ` (${tn('bp.force.n', f.lines_after)})` : '';
        return { tone: 'warn', text: `${head}${n} ${f.waits_for === 'compaction' ? t('bp.force.waitCompaction') : t('bp.force.waitRestart')}` };
      }
      case 'not_started': return { tone: 'info', text: t('bp.force.notStarted') };
      case 'unknown': return { tone: 'info', text: t('bp.force.unknown') };
      default: return null;
    }
  }
  /** a folded block in one line */
  function summary(s: Source): string {
    switch (s.key) {
      case 'identity': return `${cx?.bot.name || bot.name} · ${cx?.bot.workspace || bot.workspace}`;
      case 'rules': return t('bp.sum.rules', { pct: s.share_pct ?? 0 });
      case 'abilities': return mode === 'full' ? t('bp.sum.abilitiesFull') : t('bp.sum.abilities');
      case 'project': return s.project.length ? tn('bp.sum.project', s.project.length) : t('bp.sum.projectNone');
      case 'servers': return s.strict || mode !== 'full' ? t('bp.sum.serversOwn') : tn('bp.sum.servers', s.servers.length);
      case 'diary': return !opts.diary ? t('bp.sum.diaryOff') : tn('bp.sum.diary', s.days.length);
      // the figure on the right says what the bot sees; that it writes is a line of its own under the title
      case 'conversations': return '';
      // the note of the tasks as it would go now: its size against its limit, or that it says nothing
      case 'items': return s.text ? t('bp.of', { n: chars(s.chars ?? s.text.length), limit: chars(s.limit ?? 1500) }) : t('bp.items.none');
      case 'voice': return t('bp.voice.sum');
      case 'recap': return '';   // (its size stands on the right, as a text's)
      case 'rooms': return tn('bp.sum.rooms', s.rooms.length);
      default: return isText(s.key) && s.limit ? t('bp.of', { n: chars(rd.text[s.key].length), limit: chars(s.limit) }) : '';
    }
  }
  // ---- the retelling the chat's engine was given: the panel has its size alone — the text is an event of the shown conversation, read when the block's text is
  // opened, and once more when it did not come
  let recap = $state<{ key: string; text: string; err: string } | null>(null);
  async function openRecap(s: Source) {
    rd.openText.recap = !rd.openText.recap; const seq = s.told?.seq, chat = cx?.now.thread ?? cx?.now.chat_session; if (!rd.openText.recap || !seq || !chat) return;
    const key = `${chat}:${seq}:${s.told?.at}`; if (recap?.key === key && !recap.err) return; recap = null;
    try { const text = String((await api.sessionEvent(bot.workspace, chat, seq))?.data?.text ?? ''); recap = { key, text: text || t('bp.recap.none'), err: '' }; } catch (e) { recap = { key, text: '', err: msg(e) }; }
  }
  // (another retelling, another conversation: folded — the text that is open is not its own)
  $effect(() => { const s = cx?.sources.find(x => x.key === 'recap')?.told; const k = `${cx?.now.thread ?? cx?.now.chat_session}:${s?.seq}:${s?.at}`; untrack(() => { if (recap && recap.key !== k) { recap = null; rd.openText.recap = false; } }); });
  /** how many tools the bot's own server gives */
  const botTools = $derived(sources.find(x => x.key === 'abilities')?.abilities.filter(a => a.kind === 'bot').length ?? 0);
  const pieces = $derived(cx?.prompt ? cx.prompt.parts.filter(p => p.to > p.from).map(p => ({ key: p.key, text: cx!.prompt!.text.slice(p.from, p.to) })) : []);
</script>

{#snippet sw(on: boolean, label: string, onclick: () => void, key: string)}
  <label class="swl" data-sw={key}><button type="button" class="switch" class:on role="switch" aria-checked={on} aria-label={label} {onclick}></button><span>{label}</span></label>
{/snippet}

{#snippet editor(k: TextKey, limit: number)}
  {@const dirty = dirtyOf(k)}
  <textarea id="{uid}-{k}" class:mono={k === 'memory'} rows={k === 'soul' ? 9 : k === 'owner' ? 5 : 11} aria-label={t(`bp.src.${k}`)} aria-describedby="{uid}-{k}-say" placeholder={t(`bp.example.${k}`)} bind:value={rd.text[k]} disabled={!rd.loaded || rd.saving !== ''}></textarea>
  {#if rd.saveErr[k]}<div class="ferr" role="alert">{rd.saveErr[k]}</div>{/if}
  {#if rd.text[k].length > limit}<div class="ferr" role="status">{t('bots.memOver', { n: (rd.text[k].length - limit).toLocaleString() })}</div>{/if}
  {#if dirty}<div class="facts"><button class="sm ghost" disabled={rd.saving !== ''} onclick={() => (rd.text[k] = rd.base[k])}>{t('bots.f.revert')}</button><button class="sm primary" disabled={rd.saving !== '' || (rd.text[k].length > limit && rd.text[k].length >= rd.base[k].length)} onclick={() => save(k)}>{rd.saving === k ? t('bots.f.saving') : t('common.save')}</button></div>{/if}
{/snippet}

{#snippet ro(body: string)}<pre class="ro">{body}</pre>{/snippet}

{#snippet heldWhy(p: Proposal)}
  <!-- what an entry looks like and whose turn it came in, in plain words: each part keeps together, the second goes under
       the first when they do not fit -->
  {#if p.reason || p.turn}<p class="hint held-why" data-held-why>{#if p.reason}<span class="why">{t(p.reason === 'exfil' ? 'bp.held.exfil' : 'bp.held.instruction')}</span>{/if}{#if p.reason && p.turn}{' '}{/if}{#if p.turn}<span class="why">{p.reason ? '· ' : ''}{t(p.turn === 'owner' ? 'bp.held.turnOwner' : 'bp.held.turnOther')}</span>{/if}</p>{/if}
{/snippet}

{#snippet proposal(p: Proposal)}
  {#if p.held}{@render held(p)}{:else}
  <!-- a proposal the screening flagged (`reason`): the warning sign, what it looks like right under its text in the warning
       tone, and neither button the primary one — nothing nudges the owner to accept it. Without `reason` — as always -->
  {@const flagged = !!p.reason}
  <div class="prop" class:flagged data-proposal={p.kind} data-reason={p.reason ?? undefined} role="group" aria-labelledby="{uid}-p-{p.id}">
    <div class="ph"><Icon name={flagged ? 'alert' : 'sparkles'} size="s" /><b id="{uid}-p-{p.id}">{t(p.kind === 'soul' ? (p.by === 'sleep' ? 'bp.prop.soulSleep' : 'bp.prop.soul') : p.by === 'sleep' ? 'bp.prop.ownerSleep' : 'bp.prop.owner')}</b><span class="sp"></span><span class="muted num">{stamp(p.at)}</span></div>
    <p class="pt">«{p.text}»</p>
    {#if flagged}{@render heldWhy(p)}{/if}
    {#if p.why}<p class="hint">{t('bp.prop.why', { why: p.why })}</p>{/if}
    <div class="facts"><button class={flagged ? 'sm' : 'sm ghost'} disabled={!!rd.busy} onclick={() => decide(p, false)}>{t('bp.prop.no')}</button><button class={flagged ? 'sm' : 'sm primary'} disabled={!!rd.busy} onclick={() => decide(p, true)}>{p.kind === 'soul' ? t('bp.prop.add') : t('bp.prop.addOwner')}</button></div>
  </div>
  {/if}
{/snippet}

{#snippet held(p: Proposal)}
  <!-- an entry the screening held: the form of a proposal, a warning mark instead of the sparkles; the bot's words as the
       adapter keeps them (secrets masked), what they look like and whose turn they came in. Neither button is the primary one:
       a highlighted "Write it" would push towards writing what looks planted -->
  <div class="prop held" data-proposal={p.kind} data-held={p.reason ?? ''} data-turn={p.turn ?? ''} role="group" aria-labelledby="{uid}-p-{p.id}">
    <div class="ph"><Icon name="alert" size="s" /><b id="{uid}-p-{p.id}">{t(p.kind === 'owner' ? 'bp.held.owner' : 'bp.held.memory')}</b><span class="sp"></span><span class="muted num">{stamp(p.at)}</span></div>
    <p class="pt">«{p.text}»</p>
    {@render heldWhy(p)}
    {#if rd.decideErr?.id === p.id}<p class="ferr" role="alert" data-held-error>{rd.decideErr.text}</p>{/if}
    <div class="facts"><button class="sm" data-act="reject" disabled={!!rd.busy} onclick={() => decide(p, false)}>{t('bp.prop.decline')}</button><button class="sm" data-act="accept" disabled={!!rd.busy} onclick={() => decide(p, true)}>{t('bp.held.write')}</button></div>
  </div>
{/snippet}

{#snippet controls(k: SourceKey)}
  <!-- the options, in the header of the block they belong to: the same switches as in "Settings → Memory and sleep"; a
       folded block keeps them under its title, so what is off is always said -->
      {#if k === 'soul'}{@render sw(opts.propose_soul, t('bp.sw.soulProposals'), () => setOpt({ propose_soul: !opts.propose_soul }), 'propose_soul')}{/if}
      <!-- whether the bot's entries are screened for planted instructions: a quiet line, the switch is in "Settings";
           an adapter that does not screen — no line -->
      {#if k === 'rules' && cx?.screening}<p class="mark screen-line" class:ok={opts.screen} data-screen={opts.screen ? 'on' : 'off'}><Icon name="shield" size="s" /><span>{t(opts.screen ? 'bp.screen.on' : 'bp.screen.off')}</span></p>{/if}
      {#if k === 'owner'}{@render sw(opts.owner_approval, t('bp.sw.ownerConsent'), () => setOpt({ owner_approval: !opts.owner_approval }), 'owner_approval')}{/if}
      {#if k === 'diary'}{@render sw(opts.diary, t('bp.sw.diary'), () => setOpt({ diary: !opts.diary }), 'diary')}{#if !opts.diary}<p class="offline">{t('bp.sw.diaryOff')}</p>{/if}{/if}
      {#if k === 'conversations' && cv}
        <!-- which conversations the bot sees, and whether it may write to those it did not start -->
        {@const scope = cv.access.conversations}
        <div class="seg cv-seg" role="group" aria-label={t('bp.cv.scope')} data-conv-scope={scope}>
          <button type="button" data-scope="all" class:active={scope === 'all'} aria-pressed={scope === 'all'} disabled={rd.convBusy} onclick={() => scope !== 'all' && setAccess({ conversations: 'all' })}>{t('bp.cv.all')}</button>
          <button type="button" data-scope="selected" class:active={scope === 'selected'} aria-pressed={scope === 'selected'} disabled={rd.convBusy} onclick={() => scope !== 'selected' && setAccess({ conversations: 'selected' })}>{t('bp.cv.selected')}</button>
        </div>
        {@render sw(cv.access.write, t('bp.cv.write'), () => setAccess({ write: !cv.access.write }), 'conv_write')}
        {#if cv.access.write}<p class="sw-note" data-conv-write-on>{t('bp.cv.writeOn')}</p>{/if}
        <!-- only when the write rule changed after the chat started: the list itself is read anew at every call -->
        {#if cvForce}<div class="mark {cvForce.tone} sw-note" data-force="changed"><Icon name="info" size="s" /><span>{cvForce.text}</span></div>{/if}
        {#if rd.convErr}<p class="ferr sw-note" role="alert" data-conv-error>{rd.convErr}</p>{/if}
      {/if}
      {#if k === 'memory'}
        {@const sl = cx?.sleep ?? null}
        {@const fl = cx?.flush ?? null}
        <div class="sleep" class:off={!opts.sleep} data-sleep>
          {@render sw(opts.sleep, t('bp.sw.sleep'), () => setOpt({ sleep: !opts.sleep }), 'sleep')}
          {#if !opts.sleep}<p class="offline">{opts.compress_in_chat ? t('bp.sw.sleepOff') : t('bp.sw.sleepOffFull')}</p>{/if}
          {#if sl}
            {@const last = sl.last}
            {#if last}
              <p class="sl-line" class:bad={last.result === 'failed'} data-sleep-last={last.result}><Icon name={last.result === 'failed' ? 'alert' : 'moon'} size="s" /><span>{last.result === 'failed' ? t('bp.sw.lastFailed', { when: stamp(last.at), reason: last.reason ?? '—' }) : last.result === 'nothing' ? t('bp.sw.lastNothing', { when: stamp(last.at) }) : last.result === 'rejected' ? t('bp.sw.lastRejected', { when: stamp(last.at) }) : last.result === 'pending' ? t('bp.sw.lastPending', { when: stamp(last.at) }) : t('bp.sw.lastSleep', { when: stamp(last.at), nums: t('bp.sleepNums', { added: last.added, merged: last.merged, replaced: last.replaced, removed: last.removed }) })}{#if last.cost_usd}{' · '}<span class="num">${last.cost_usd < 0.01 ? last.cost_usd.toFixed(4) : last.cost_usd.toFixed(2)}</span>{/if}</span></p>
            {:else}<p class="sl-line"><Icon name="moon" size="s" /><span>{t('bp.sw.noSleep')}</span></p>{/if}
            {#if last && last.left.total && (last.result === 'applied' || last.result === 'pending')}<p class="sl-line muted" data-sleep-left><span class="sl-pad"></span><span>{leftOut(last.left)}</span></p>{/if}
            {#if opts.sleep && sl.next_at}<p class="sl-line muted" data-sleep-next><span class="sl-pad"></span><span>{t('bp.sw.next', { when: whenAhead(sl.next_at) })}</span></p>{/if}
            {#if sl.error}<p class="ferr" role="alert">{sl.error}</p>{/if}
            <div class="sl-act">
              <button type="button" class="xs" disabled={!!rd.busy || !opts.diary || !!sl.pending} aria-describedby="{uid}-sleep-h" onclick={sleepNow}>{#if rd.busy === 'sleep'}<span class="spin" aria-hidden="true"></span> {t('bp.sw.sleeping')}{:else}<Icon name="moon" size="s" /> {t('bp.sw.sleepNow')}{/if}</button>
              <span class="hint" id="{uid}-sleep-h">{rd.busy === 'sleep' ? t('bp.sw.sleepingLong') : !opts.diary ? t('bp.sw.needDiary') : sl.pending ? t('bp.sw.pendingFirst') : !opts.sleep ? t('bp.sw.nowEvenOff') : ''}</span>
            </div>
            {#if rd.sleepErr}<p class="ferr" role="alert" data-sleep-error>{rd.sleepErr}</p>{/if}
          {/if}
        </div>
        <!-- the write before compaction: a switch like the sleep's above it — on, when it last wrote and how much; off, what is
             lost. What it is and its threshold are in "Settings". An adapter without it — nothing -->
        {#if fl}
          <div class="sleep" class:off={!opts.flush} data-flush={opts.flush ? 'on' : 'off'}>
            {@render sw(opts.flush, t('bp.sw.flush'), () => setOpt({ flush: !opts.flush }), 'flush')}
            {#if !opts.flush}<p class="offline" data-flush-off>{t('bp.sw.flushOff')}</p>
            {:else if fl.last}
              {@const nums = flushNums(fl.last.added, fl.last.notes)}
              <p class="sl-line" data-flush-last><Icon name="edit" size="s" /><span>{nums ? t('bp.sw.flushLast', { when: stamp(fl.last.at), nums }) : t('bp.sw.flushLastNone', { when: stamp(fl.last.at) })}</span></p>
            {:else}<p class="sl-line" data-flush-last="never"><Icon name="edit" size="s" /><span>{t('bp.sw.flushNever')}</span></p>{/if}
          </div>
        {/if}
      {/if}
{/snippet}

{#snippet src(s: Source)}
  {@const k = s.key}
  <!-- (the instructions of a room are the owner's: he changes them there) -->
  {@const locked = !s.editable && k !== 'diary' && k !== 'conversations' && k !== 'rooms'}
  {@const isOff = !s.enabled || (k === 'diary' && !opts.diary)}
  {@const f = force(s)}
  {@const isOpen = rd.openSrc[k] ?? true}
  <section class="src" class:locked class:off={isOff} data-src={k} style="--src: {srcColor(k)}" aria-labelledby="{uid}-{k}-t">
    <div class="sh">
      <button type="button" class="st" aria-expanded={isOpen} aria-controls="{uid}-{k}-b" onclick={() => (rd.openSrc[k] = !isOpen)}><Icon name="chevD" size="s" /><b id="{uid}-{k}-t">{t(`bp.src.${k}`)}</b>{#if locked}<span class="lk" title={t(s.writer === 'engine' ? 'bp.locked.engine' : 'bp.locked.system')}><Icon name="lock" size="s" /><span class="vh">{t(s.writer === 'engine' ? 'bp.locked.engine' : 'bp.locked.system')}</span></span>{/if}{#if !isOpen && !isText(k) && summary(s)}<span class="ssum">· {summary(s)}</span>{/if}{#if !isOpen && s.conv?.access.write}<span class="sline" data-conv-writes>{t('bp.cv.writes')}</span>{/if}</button>
      {#if isText(k) && s.limit}<span class="size num" class:over={rd.text[k].length > s.limit}>{t('bp.of', { n: chars(rd.text[k].length), limit: chars(s.limit) })}</span>{/if}
      {#if s.conv}<span class="size num" data-conv-figure>{convFigure(s.conv)}</span>{/if}
      {#if s.told && s.chars && s.limit}<span class="size num" data-recap-size>{t('bp.of', { n: chars(s.chars), limit: chars(s.limit) })}</span>{/if}
    </div>
    <!-- the conversations fold to one line: their figure says what the bot sees -->
    {#if !isOpen && !s.conv}{@render controls(k)}{/if}
    <div class="sbody-wrap" id="{uid}-{k}-b" hidden={!isOpen}>
      <div class="smeta">
        {#if s.file}<span class="mono path" title={s.file}>{s.file}</span>{/if}
        <span class="badge">{who(s)}</span><span class="badge" class:dem={s.read === 'demand'}>{k === 'recap' ? t('bp.when.recap', { when: s.told?.at ? dayTime(s.told.at) : '—' }) : t(`bp.when.${s.read}`)}</span>
      </div>
      <p class="sd" id="{uid}-{k}-say">{say(s)}</p>
      <!-- "Only selected" hides conversations from the bot's tools; it is not a lock, and the panel says so — in the words of
           the bot's mode: in the full mode the bot has a command line itself -->
      {#if s.conv?.access.conversations === 'selected'}<p class="hint" data-conv-nolock={mode === 'full' ? 'full' : 'dispatcher'}>{t(mode === 'full' ? 'bp.cv.notLockFull' : 'bp.cv.notLock')}</p>{/if}
      {#if s.read === 'start' && s.share_pct != null}<div class="sz"><span class="bar" aria-hidden="true"><i style="width: {Math.max(s.share_pct > 0 ? 1 : 0, s.share_pct)}%"></i></span><span class="num">{t('bp.share', { pct: s.share_pct })}</span></div>{/if}
      {#if s.over}<div class="mark warn" data-over><Icon name="alert" size="s" /><span>{t('bp.over')}</span></div>{/if}
      {#if f && !s.conv}<div class="mark {f.tone}" data-force={s.in_force.state}><Icon name={f.tone === 'ok' ? 'check' : f.tone === 'warn' ? 'alert' : 'info'} size="s" /><span>{f.text}</span></div>{/if}
      {#if isOpen}{@render controls(k)}{/if}
      <div class="sbody">
        {#if isText(k) && s.editable}
          {@render editor(k, s.limit ?? 8000)}
          {#if k === 'owner'}
            {#if opts.owner_approval}<p class="hint">{t('bp.owner.ask')}</p>
            {:else if ownerToday}<p class="ownline" data-owner-last><span>{t('bp.owner.last', { text: ownerToday.line ?? '' })}</span> · <button type="button" class="lnk" disabled={!!rd.busy} onclick={() => undo(ownerToday!)}>{t('bp.owner.undo')}</button></p>{/if}
          {/if}
        {:else if k === 'identity'}
          {@render ro(s.text ?? '')}
        {:else if k === 'rules'}
          <button type="button" class="xs ghost tgl" aria-expanded={!!rd.openText.rules} aria-controls="{uid}-rules-text" onclick={() => (rd.openText.rules = !rd.openText.rules)}><Icon name="chevD" size="s" /> {rd.openText.rules ? t('bp.hideText') : t('bp.showText')}</button>
          {#if rd.openText.rules}<div id="{uid}-rules-text">{@render ro(s.text ?? '')}</div>{/if}
        {:else if k === 'abilities'}
          <div class="cancan" data-cancan>
            <div class="cc yes"><div class="cch" id="{uid}-can"><Icon name="check" size="s" /> {t('bp.can')}</div><ul aria-labelledby="{uid}-can">
              {#if mode === 'full'}<li>{t('bp.can.f.all')}</li><li>{t('bp.can.f.lead')}</li><li>{t('bp.can.f.mem')}</li>
              {:else}<li>{t('bp.can.d.read')}</li><li>{t('bp.can.d.lead')}</li><li>{t('bp.can.d.mem')}</li><li>{t('bp.can.d.todo')}</li>{/if}
              <!-- the conversations of the workspace, as the same answer has them; an adapter without that source — no line -->
              {#if cv}<li data-can-conv>{cv.access.conversations === 'all' ? t('bp.can.convAll') : t('bp.can.convSel', { n: cv.visible })}</li>{#if cv.access.write}<li data-can-conv-write>{t('bp.can.convWrite')}</li>{/if}{/if}
            </ul></div>
            <div class="cc no"><div class="cch" id="{uid}-cant"><Icon name="x" size="s" /> {t('bp.cannot')}</div><ul aria-labelledby="{uid}-cant">
              {#if mode !== 'full'}<li>{t('bp.cant.d.run')}</li><li>{t('bp.cant.d.edit')}</li><li>{t('bp.cant.d.net')}</li><li>{t('bp.cant.d.keys')}</li>{/if}
              {#if cv && !cv.access.write}<li data-cant-conv-write>{t('bp.cant.convWrite')}</li>{/if}
              <li>{t('bp.cant.answer')}</li><li>{t('bp.cant.limits')}</li>
            </ul></div>
          </div>
          {#if s.abilities.length}
            <button type="button" class="xs ghost tgl" aria-expanded={!!rd.openText.abilities} aria-controls="{uid}-cli" onclick={() => (rd.openText.abilities = !rd.openText.abilities)}><Icon name="chevD" size="s" /> {t('bp.asCli')}</button>
            {#if rd.openText.abilities}
              <div class="cli" id="{uid}-cli" data-cli>
                {#each [['bot', 'bp.tools.bot'], ['allowed', 'bp.tools.allowed'], ['denied', 'bp.tools.denied']] as [kind, label] (kind)}
                  {@const list = s.abilities.filter(a => a.kind === kind)}
                  {#if list.length}
                    <div class="clh">{t(label)}</div>
                    {#if kind === 'bot'}<ul class="tl">{#each list as x (x.name)}<li><b class="mono">{x.name.replace(/^mcp__bot__/, '')}</b> <span>{x.about}</span></li>{/each}</ul>
                    {:else}<p class="mono chipline">{list.map(x => (x.name === '*' ? t('bp.tools.all') : x.name)).join(' · ')}</p>{/if}
                  {/if}
                {/each}
              </div>
            {/if}
          {/if}
        {:else if k === 'project'}
          {#if !s.project.length}<p class="example">{t('bp.files.none')}</p>{/if}
          <ul class="files">
            {#each s.project as fl (fl.path)}
              <li class="fl" data-path={fl.path}>
                <div class="flh"><span class="mono fp">{fl.path}</span><span class="badge">{fl.scope === 'user' ? t('bp.files.user') : t('bp.files.project')}</span>{#if fl.read === 'demand'}<span class="badge dem">{t('bp.files.demand')}</span>{/if}<span class="num muted">{tn('bp.chars', fl.chars, { n: chars(fl.chars) })}</span></div>
                <button type="button" class="xs ghost tgl" aria-expanded={!!rd.openText[fl.path]} onclick={() => (rd.openText[fl.path] = !rd.openText[fl.path])}><Icon name="chevD" size="s" /> {rd.openText[fl.path] ? t('bp.files.close') : t('bp.files.open')}</button>
                {#if rd.openText[fl.path]}{@render ro(fl.text)}{#if fl.cut}<p class="hint">{t('bp.files.cut')}</p>{/if}{/if}
              </li>
            {/each}
          </ul>
        {:else if k === 'servers'}
          {#if s.strict || mode !== 'full'}<p class="plain">{t('bp.servers.only', { n: botTools })}</p>
          {:else}<ul class="srv">{#each s.servers as x (x.name)}<li><b class="mono">{x.name}</b> <span class="badge">{x.from === 'bot' ? t('bp.servers.own') : t('bp.servers.ws')}</span></li>{/each}</ul>{/if}
        {:else if k === 'conversations' && s.conv}
          <BotConversations conv={s.conv} busy={rd.convBusy} ontick={tick} onbulk={bulk} />
        {:else if k === 'voice' && s.call}
          <p class="plain" data-voice-at>{s.call.at ? t('bp.voice.at', { when: dayTime(s.call.at) }) : t('bp.voice.next')}</p>
          <button type="button" class="xs ghost tgl" aria-expanded={!!rd.openText.voice} aria-controls="{uid}-voice-text" onclick={() => (rd.openText.voice = !rd.openText.voice)}><Icon name="chevD" size="s" /> {rd.openText.voice ? t('bp.hideText') : t('bp.showText')}</button>
          {#if rd.openText.voice}<div id="{uid}-voice-text" data-voice-text>{@render ro(s.text ?? '')}<p class="plain">{t('bp.voice.rules')}</p><div lang="en">{@render ro(s.call.rules)}</div><p class="plain">{t('bp.voice.note')}</p><div lang="en">{@render ro(s.call.note)}</div></div>{/if}
        {:else if k === 'recap' && s.told}
          <button type="button" class="xs ghost tgl" aria-expanded={!!rd.openText.recap} aria-controls="{uid}-recap-text" onclick={() => openRecap(s)}><Icon name="chevD" size="s" /> {rd.openText.recap ? t('bp.hideText') : t('bp.showText')}</button>
          {#if rd.openText.recap}<div id="{uid}-recap-text" data-recap-text lang={recap?.text ? 'en' : undefined}>{#if recap?.err}<p class="ferr" role="alert">{recap.err}</p>{:else}{@render ro(recap?.text ?? t('common.loading'))}{/if}</div>{/if}
        {:else if k === 'rooms'}
          <ul class="files">
            {#each s.rooms as x (x.room)}<li class="fl" data-src-room={x.room}><button type="button" class="lnk fp" title={t('rm.open')} onclick={() => ui.openRoom(x.room)}>{x.name}</button>{@render ro(x.text)}</li>{/each}
          </ul>
        {:else if k === 'items'}
          <!-- the note as it would go with the next message of the conversation shown: the platform's text, as it is -->
          {#if s.text}<div data-items-note>{@render ro(s.text)}</div>{:else}<p class="example" data-items-note-none>{t('bp.items.none')}</p>{/if}
        {:else if k === 'diary' && opts.diary}
          {#if !s.days.length}<p class="example">{t('bp.diary.empty')}</p>{/if}
          {#each s.days as d (d.day)}
            <div class="dday" data-day={d.day}>
              <button type="button" class="xs ghost tgl" aria-expanded={!!rd.openDay[d.day]} onclick={() => toggleDay(d.day)}><Icon name="chevD" size="s" /> {tn('bp.diary.day', d.lines, { day: dayShort(d.day) })}</button>
              {#if rd.openDay[d.day] && rd.dayLines[d.day]}
                <ol class="dl">{#each rd.dayLines[d.day] as l, i (i)}<li><span class="num muted">{hm(l.ts)}</span><span class="dtx">{l.text}</span><span class="from {l.origin}">{t(`bp.from.${l.origin}`)}</span></li>{/each}</ol>
              {/if}
            </div>
          {/each}
        {/if}
      </div>
      {#if isText(k)}<BotHistory botId={bot.id} file={k} last={lastOf(k)} count={cx?.history_counts?.[k] ?? null} bind:open={rd.openHist[k]} busy={rd.saving !== ''} onchanged={() => reread()} />{/if}
    </div>
  </section>
  {#if k === 'soul' && opts.propose_soul}{#each cx?.proposals.filter(p => p.kind === 'soul') ?? [] as p (p.id)}{@render proposal(p)}{/each}{/if}
  {#if k === 'owner'}{#each cx?.proposals.filter(p => p.kind === 'owner') ?? [] as p (p.id)}{@render proposal(p)}{/each}{/if}
  <!-- an entry the bot wanted to write to its memory, held by the screening: under the block, as the proposals of the two
       texts above stand under theirs -->
  {#if k === 'memory'}{#each cx?.proposals.filter(p => p.kind === 'memory') ?? [] as p (p.id)}{@render held(p)}{/each}{/if}
  {#if k === 'memory'}<p class="hint mem-note" data-mem-note>{t('bp.memNote')}</p>{/if}
  {#if k === 'memory' && cx?.sleep?.pending}
    {@const r = cx.sleep.pending}
    <div class="prop" data-proposal="sleep" role="group" aria-labelledby="{uid}-sleep-p">
      <div class="ph"><Icon name="moon" size="s" /><b id="{uid}-sleep-p">{t('bp.prop.sleep', { nums: t('bp.sleepNums', { added: r.added, merged: r.merged, replaced: r.replaced, removed: r.removed }) })}</b><span class="sp"></span><span class="muted num">{stamp(r.at)}</span></div>
      <p class="hint">{t('bp.prop.sleepSize', { before: tn('bp.lines', r.before_entries), after: r.after_entries })}{r.proposals.length ? ` · ${t('bp.prop.sleepAlso', { n: r.proposals.length })}` : ''}</p>
      {#if r.proposals.length}<ul class="sp-props">{#each r.proposals as x, i (i)}<li>{t(x.kind === 'soul' ? 'bp.prop.toSoul' : 'bp.prop.toOwner')}: «{x.text}»</li>{/each}</ul>{/if}
      {#if r.left.total}<p class="hint" data-sleep-left>{leftOut(r.left)}</p>{/if}
      <button type="button" class="xs ghost tgl" aria-expanded={rd.sleepDiff} onclick={() => (rd.sleepDiff = !rd.sleepDiff)}><Icon name="chevD" size="s" /> {t('bp.hist.diff')}</button>
      {#if rd.sleepDiff}
        {@const d = lineDiff(r.before, r.after)}
        <div class="diff" data-sleep-diff>
          <div class="dh">{t('bp.hist.was')}</div>
          <pre class="dt">{#each d.was as l, i (i)}{#if l.gone}<del><BotLine text={l.text} /></del>{:else}<span><BotLine text={l.text} /></span>{/if}{/each}</pre>
          <div class="dh">{t('bp.hist.now')}</div>
          <pre class="dt">{#each d.now as l, i (i)}{#if l.added}<ins><BotLine text={l.text} /></ins>{:else}<span><BotLine text={l.text} /></span>{/if}{/each}</pre>
        </div>
      {/if}
      <div class="facts"><button class="sm ghost" disabled={!!rd.busy} onclick={() => sleepDecide(false)}>{t('bp.prop.decline')}</button><button class="sm primary" disabled={!!rd.busy} onclick={() => sleepDecide(true)}>{t('bp.prop.accept')}</button></div>
    </div>
  {/if}
{/snippet}

{#snippet whole(c: PanelContext)}
  <div class="whole" data-whole id="{uid}-whole">
    <p class="hint">{c.prompt?.of === 'running' ? t(START_WORDS[c.prompt.reason ?? ''] ?? 'bp.start.running', { when: c.prompt.at ? dayTime(c.prompt.at) : '—', engine: engineTitle(c.bot.engine ?? 'claude') }) : c.prompt?.known === false ? t('bp.start.unknown') : t('bp.start.next')} {t('bp.start.colours')}</p>
    <div class="wp" data-piece="hidden" style="--src: {srcColor('hidden')}"><span class="wk">{t('bp.start.hiddenLabel')}</span><pre>{t('bp.start.hidden')}</pre></div>
    {#each pieces as p, i (i)}
      <div class="wp" data-piece={p.key} style="--src: {srcColor(p.key)}"><span class="wk">{t(`bp.src.${p.key}`)}</span><pre>{p.text}</pre></div>
    {/each}
    <p class="hint">{t('bp.start.engineAdds')}</p>
  </div>
{/snippet}

{#snippet map(c: PanelContext)}
  <BotFold title={t('bp.map')} summary={mapSummary} bind:open={rd.open.map} blk="map">
    <!-- which conversation's start text, context and rights this is, and what is the same in every conversation -->
    {#if several && shown}<p class="hint" data-map-thread={shown.common ? 'chat' : shown.session}>{shown.common ? t('bp.th.aboutChat') : t('bp.th.about', { title: shownName })}</p>{/if}
    <div class="mtop">{#if c.prompt}<span class="muted">{t('bp.map.start', { chars: chars(c.prompt.chars) })}</span>{/if}<button type="button" class="xs whole-btn" aria-expanded={rd.open.whole} aria-controls="{uid}-whole" disabled={!c.prompt} onclick={() => (rd.open.whole = !rd.open.whole)}><Icon name="eye" size="s" /> {rd.open.whole ? t('bp.map.hideWhole') : t('bp.map.whole')}</button></div>
    {#if rd.open.whole && c.prompt}{@render whole(c)}{/if}
    <p class="hidden-line" data-hidden><Icon name="eyeOff" size="s" /><span>{t('bp.map.hidden')}{#if c.now.engine_tokens}{' · '}{t('bp.map.hiddenSize', { n: (c.now.engine_tokens / 1000).toLocaleString(undefined, { maximumFractionDigits: 1 }) })}{/if}</span></p>
    <!-- a chat on another engine than Claude Code — how the bot's rules reach that engine (the rules file, when it is the
         way) and what the bot does not have there, in plain words. A Claude Code chat: nothing here, as before -->
    {#if c.bot.engine && c.bot.engine !== 'claude'}
      {@const how = c.prompt?.delivery ?? c.bot.delivery}
      <div class="eng-note" data-engine={c.bot.engine} data-delivery={how ?? ''}>
        {#if how}<p class="mark info" data-delivery-line><Icon name="info" size="s" /><span><b>{engineTitle(c.bot.engine)}</b>: {t(`bp.eng.${how}`)}{#if how === 'rules_file' && c.bot.rules_file}{' '}<span class="mono path" data-rules-file>{c.bot.rules_file}</span>{/if}</span></p>{/if}
        {#if c.bot.lacks.length}
          <p class="hint" id="{uid}-lacks">{t('bp.eng.lacks')}</p>
          <ul class="lacks" aria-labelledby="{uid}-lacks">{#each c.bot.lacks as l (l)}<li data-lack={l}>{t(`bp.lack.${l}`)}</li>{/each}</ul>
        {/if}
      </div>
    {/if}
    {#if c.proposals_error}<p class="ferr" role="alert">{t('bp.proposalsError', { msg: c.proposals_error })}</p>{/if}
    {#each PLACES as g (g)}
      {@const list = sources.filter(s => GROUP[s.key] === g)}
      {#if list.length}<h4 class="grp-h">{t(`bp.grp.${g}`)}</h4>{#each list as s (s.key)}{@render src(s)}{/each}{/if}
    {/each}
    <p class="hint chat-too">{t('bp.map.chatToo')}</p>
  </BotFold>
{/snippet}

<div class="bot-side" data-side-tab={tab}>
  <div class="side-body" class:form-body={tab === 'settings'}>
    <!-- (a task's card stands at the top of "Work", without the portrait over it) -->
    {#if portrait && !cardOpen}
    <div class="portrait" data-portrait={bot.id}>
      <BotAvatar avatar={bot.avatar} size={104} live={st.kind === 'stopped' ? null : bot.id} state={st.kind} amp={0.6} />
      <b class="pn">{bot.name}</b>
      <span class="ps" class:warn={st.waiting > 0}>{bot.workspace} · {botStateText(st)}</span>
      <!-- which of the bot's conversations the panel is about: said only when the bot has more than one -->
      {#if tab !== 'settings' && several && shown}<span class="pc" data-panel-thread={shown.common ? 'chat' : shown.session} aria-busy={behind && rd.loading}><Icon name={shown.common ? 'home' : 'chat'} size="s" /><span>{shownName}</span></span>{/if}
      {#if tab !== 'settings' && behind && rd.loadErr}<span class="ferr" role="alert" data-panel-thread-error>{rd.loadErr}</span>{/if}
    </div>
    {/if}
    {#if tab === 'settings'}
      {#key bot.id}<BotForm {bot} ondone={saved} />{/key}
    {:else if tab === 'work'}
      <!-- what is not read from the workspace — the bot's record, its tasks from the service's copy, its workers from the tree —
           is there whether "bot context" came or not (a stopped workspace answers it with a refusal) -->
      <!-- (after the owner's "Pause" or "Stop everything": a read begun after it — how the adapter holds the bot
      now) -->
      <BotWork {bot} cx={rd.loaded ? cx : null} ctxErr={rd.loaded ? '' : rd.loadErr} onthread={showThread} onworker={openWorker} onconv={openThread} onpaused={() => void reread()} />
      {#if rd.loadErr && rd.loaded}<p class="hint warn" role="status">{t('ux.refreshFailed')}</p>{/if}
    {:else if rd.loadErr && !rd.loaded}
      <div class="note" role="alert" data-load-error><Icon name="alert" size="s" /><span>{rd.loadErr || (running ? '' : t('bots.memStopped'))}</span><button class="sm" disabled={rd.loading} onclick={() => rd.load()}>{t('common.retry')}</button></div>
    {:else if !rd.loaded || !cx}
      <p class="muted sm" role="status">{t('common.loading')}</p>
    {:else}
      {@render map(cx)}
      <BotChronicle events={chronEvents} proposals={cx.proposals} bind:open={rd.open.chronicle} more={chronMore} loading={rd.olderLoading} onmore={earlier} onworker={openWorker} onconv={openConv} hasConv={(id) => !!sessionOf(id)} isWorker={(id) => sessionOf(id)?.bot?.kind === 'worker'} mainChat={bot.chat_session} convTitle={(id) => { const s = sessionOf(id); return s ? s.label || s.title || null : null; }} />
      {#if rd.loadErr}<p class="hint warn" role="status">{t('ux.refreshFailed')}</p>{/if}
    {/if}
  </div>
</div>

<style>
  .bot-side { display: flex; flex-direction: column; min-height: 0; min-width: 0; flex: 1; }
  .side-body { flex: 1; min-height: 0; overflow: auto; padding: 4px 16px 16px; display: flex; flex-direction: column; gap: 14px; }
  /* "Settings": the form has its own margins, its own scroll and its line of buttons under it — edge to edge of the view */
  .side-body.form-body { padding: 0; gap: 0; overflow: hidden; }
  /* the portrait: room above for a jump (the body scrolls and would cut it), the name wraps — it may be one long word */
  .portrait { display: flex; flex-direction: column; align-items: center; gap: 4px; padding: 44px 8px 6px; min-width: 0; text-align: center; }
  .portrait :global(.bot-ava) { margin-bottom: 8px; }
  .portrait .pn { font-size: 15px; font-weight: 600; max-width: 100%; overflow-wrap: anywhere; }
  .portrait .ps { font-size: 12px; color: var(--fg-3); max-width: 100%; overflow-wrap: anywhere; }
  .portrait .ps.warn { color: var(--warn-text, var(--warn)); }
  /* the conversation the panel is about: one line, a long title is cut */
  .portrait .pc { display: inline-flex; align-items: center; gap: 6px; max-width: 100%; min-width: 0; margin-top: 2px; padding: 2px 9px; border-radius: 999px; border: 1px solid var(--line-2); background: var(--bg-2); color: var(--fg-2); font-size: 12px; }
  .portrait .pc > span { min-width: 0; overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }
  .portrait .pc :global(svg) { flex: none; color: var(--fg-3); }
  .portrait .pc[aria-busy="true"] { opacity: .6; }
  .portrait .ferr { max-width: 100%; }
  /* On a screen no higher than 760 px (an unfolded Fold, a small laptop) the portrait stands beside its words: in height it took 240 px of the 646 the
     view has upright and of the 498 lying, and the head over it shows the bot already */
  @media (max-height: 760px) {
    .portrait { display: grid; grid-template-columns: auto minmax(0, 1fr); align-content: center; justify-items: start; gap: 1px 12px; padding: 10px 2px 2px; text-align: left; }
    .portrait :global(.bot-ava) { --ava: 48px !important; grid-row: 1 / span 3; align-self: center; margin-bottom: 0; }
    .portrait > :not(:global(.bot-ava)) { grid-column: 2; }
    .portrait .ferr { grid-column: 1 / -1; }
  }
  .vh { position: absolute; width: 1px; height: 1px; overflow: hidden; clip-path: inset(50%); white-space: nowrap; }
  .path { font-size: 11px; color: var(--fg-3); overflow-wrap: anywhere; min-width: 0; }
  .size { flex: none; font-size: 11.5px; color: var(--fg-3); white-space: nowrap; }
  .size.over { color: var(--bad); }
  .bot-side textarea { width: 100%; font-size: 12.5px; line-height: 1.5; min-height: 140px; resize: vertical; }
  .bot-side textarea.mono { font-size: 12px; }
  .bot-side textarea[id$="-owner"] { min-height: 96px; }
  .facts { display: flex; justify-content: flex-end; gap: 8px; flex-wrap: wrap; }
  .ferr { font-size: 12px; color: var(--bad); overflow-wrap: anywhere; }
  .hint { margin: 0; font-size: 11.5px; line-height: 1.45; color: var(--fg-3); overflow-wrap: anywhere; }
  .hint.warn { color: var(--warn); }
  .note { display: flex; align-items: center; gap: 8px; flex-wrap: wrap; padding: 10px 12px; border: 1px solid var(--line-2); border-radius: var(--r-2); background: var(--bg-2); color: var(--fg-2); font-size: 12.5px; }
  .note > span { flex: 1 1 160px; min-width: 0; overflow-wrap: anywhere; }
  /* ---- the map: one block per source, a coloured margin and bar for its share of the start text */
  .mtop { display: flex; align-items: center; gap: 6px 10px; flex-wrap: wrap; font-size: 11.5px; min-width: 0; }
  .mtop > span { flex: 1 1 140px; min-width: 0; overflow-wrap: anywhere; }
  .whole-btn { flex: none; }
  .hidden-line { margin: 0; display: flex; align-items: flex-start; gap: 7px; font-size: 11.5px; line-height: 1.45; color: var(--fg-3); }
  .hidden-line :global(svg) { flex: none; margin-top: 1px; }
  /* the engine of a chat that is not Claude Code's — how its rules get there, what the bot lacks there */
  .eng-note { display: flex; flex-direction: column; gap: 3px; min-width: 0; }
  .eng-note .mark b { font-weight: 600; color: var(--fg-2); overflow-wrap: anywhere; }
  .eng-note .path { font-size: 11px; }
  .lacks { margin: 0; padding-left: 20px; display: flex; flex-direction: column; gap: 2px; font-size: 11.5px; line-height: 1.45; color: var(--fg-3); min-width: 0; }
  .lacks li { overflow-wrap: anywhere; }
  .grp-h { margin: 0; font-size: 11px; font-weight: 600; letter-spacing: .06em; text-transform: uppercase; color: var(--fg-3); padding-top: 4px; }
  .src { display: flex; flex-direction: column; gap: 5px; min-width: 0; padding: 8px 0 10px 10px; border-left: 3px solid var(--src); }
  .src.off .sbody, .src.off .sd, .src.off .sz { opacity: .62; }
  .sbody-wrap { display: flex; flex-direction: column; gap: 5px; min-width: 0; }
  .sbody-wrap[hidden] { display: none; }
  .sh { display: flex; align-items: center; gap: 8px; min-width: 0; }
  .st { display: block; flex: 1 1 auto; min-width: 0; height: auto; min-height: 24px; padding: 0; border: 0; background: transparent; color: var(--fg-1); font-size: 13px; line-height: 1.45; text-align: left; white-space: normal; cursor: pointer; }
  .st > :global(svg:first-child) { display: inline-block; vertical-align: -2px; margin-right: 6px; color: var(--fg-3); transform: rotate(-90deg); transition: transform var(--dur); }
  .st[aria-expanded="true"] > :global(svg:first-child) { transform: none; }
  .st b { font-weight: 600; overflow-wrap: anywhere; }
  .ssum { color: var(--fg-3); font-size: 12px; font-weight: 400; margin-left: 5px; overflow-wrap: anywhere; }
  /* "writes to conversations" of the folded conversations: a quiet line of its own under the title, where the title's
  text starts */
  .sline { display: block; padding-left: 20px; color: var(--fg-3); font-size: 12px; font-weight: 400; line-height: 1.4; overflow-wrap: anywhere; }
  .lk { display: inline-block; vertical-align: -2px; margin-left: 5px; color: var(--fg-3); }
  .smeta { display: flex; align-items: center; gap: 4px 6px; flex-wrap: wrap; min-width: 0; }
  .badge { display: inline-flex; align-items: center; height: 18px; padding: 0 7px; border-radius: 999px; border: 1px solid var(--line-2); background: var(--bg-2); color: var(--fg-2); font-size: 10.5px; white-space: nowrap; }
  .badge.dem { border-style: dashed; color: var(--fg-3); }
  .sd { margin: 0; font-size: 12px; line-height: 1.45; color: var(--fg-2); overflow-wrap: anywhere; }
  .sz { display: flex; align-items: center; gap: 8px; font-size: 11px; color: var(--fg-3); min-width: 0; }
  .sz .bar > i { background: var(--src); }
  .sz .num { flex: none; white-space: nowrap; }
  .mark { display: flex; align-items: flex-start; gap: 6px; font-size: 11.5px; line-height: 1.45; color: var(--fg-3); min-width: 0; }
  .mark :global(svg) { flex: none; margin-top: 1px; }
  .mark > span { min-width: 0; overflow-wrap: anywhere; }
  .mark.ok :global(svg) { color: var(--ok); }
  .mark.warn { color: var(--warn); }
  .mark.info :global(svg) { color: var(--accent); }
  .swl { display: inline-flex; align-items: center; gap: 8px; cursor: pointer; font-size: 12px; color: var(--fg-2); min-width: 0; align-self: flex-start; }
  .swl > span { min-width: 0; overflow-wrap: anywhere; }
  .offline { margin: 0; font-size: 11.5px; color: var(--fg-3); line-height: 1.45; overflow-wrap: anywhere; }
  /* "All conversations / Only selected": the app's segmented switch, as wide as the block allows */
  .cv-seg { align-self: flex-start; max-width: 100%; }
  /* a little tighter than the app's .seg: both words fit the panel's 260 px; a longer language wraps inside its button */
  .cv-seg button { min-width: 0; height: auto; min-height: 26px; padding: 3px 8px; font-size: 12px; line-height: 1.25; white-space: normal; }
  /* a long label of a switch does not leave one word on its last line */
  [data-sw="conv_write"] > span { text-wrap: pretty; }
  /* a sentence under a switch starts where the switch's label does */
  .sw-note { margin: 0; padding-left: 44px; font-size: 11.5px; line-height: 1.45; color: var(--fg-3); overflow-wrap: anywhere; min-width: 0; }
  .mark.sw-note { color: var(--fg-3); }
  .ferr.sw-note { color: var(--bad); }
  .sleep { display: flex; flex-direction: column; gap: 4px; min-width: 0; }
  .sl-line { margin: 0; display: flex; align-items: flex-start; gap: 6px; font-size: 11.5px; line-height: 1.45; color: var(--fg-3); padding-left: 44px; min-width: 0; }
  .sl-line > span { min-width: 0; overflow-wrap: anywhere; }
  .sl-line :global(svg) { flex: none; margin-top: 1px; color: var(--accent); }
  .sl-line.bad { color: var(--bad); } .sl-line.bad :global(svg) { color: var(--bad); }
  .sl-pad { flex: none; width: 14px; }
  .sl-act { display: flex; align-items: center; gap: 4px 8px; flex-wrap: wrap; padding-left: 44px; }
  .sl-act button { display: inline-flex; align-items: center; gap: 5px; }
  .sl-act .hint { flex: 1 1 140px; }
  .sleep > .ferr { padding-left: 44px; margin: 0; }
  .spin { width: 11px; height: 11px; border-radius: 50%; border: 2px solid currentColor; border-right-color: transparent; animation: bspin .8s linear infinite; display: inline-block; }
  @keyframes bspin { to { transform: rotate(360deg); } }
  @media (prefers-reduced-motion: reduce) { .spin { animation: none; } }
  .sp-props { margin: 0; padding-left: 18px; font-size: 12px; color: var(--fg-2); line-height: 1.45; overflow-wrap: anywhere; }
  .diff { display: flex; flex-direction: column; gap: 4px; min-width: 0; }
  .dh { font-size: 11px; color: var(--fg-3); text-transform: uppercase; letter-spacing: .05em; }
  .dt { margin: 0; max-height: 220px; overflow: auto; padding: 6px 8px; border: 1px solid var(--line-1); border-radius: var(--r-1); background: var(--bg-2); font-family: var(--mono); font-size: 11px; line-height: 1.5; white-space: pre-wrap; overflow-wrap: anywhere; min-width: 0; }
  .dt > * { display: block; }
  .dt del { background: color-mix(in srgb, var(--bad) 14%, transparent); color: var(--fg-2); text-decoration: line-through; text-decoration-color: color-mix(in srgb, var(--bad) 60%, transparent); }
  .dt ins { background: color-mix(in srgb, var(--ok) 14%, transparent); color: var(--fg-1); text-decoration: none; }
  .sbody { display: flex; flex-direction: column; gap: 6px; min-width: 0; padding-top: 2px; container: sbody / inline-size; }
  .ro { margin: 0; max-height: 260px; overflow: auto; padding: 7px 9px; border: 1px dashed var(--line-2); border-radius: var(--r-1); background: var(--bg-2); color: var(--fg-2); font-family: var(--mono); font-size: 11px; line-height: 1.5; white-space: pre-wrap; overflow-wrap: anywhere; min-width: 0; }
  .tgl { align-self: flex-start; color: var(--fg-2); gap: 5px; display: inline-flex; align-items: center; justify-content: flex-start; height: auto; min-height: 24px; white-space: normal; text-align: left; }
  .tgl :global(svg) { transform: rotate(-90deg); transition: transform var(--dur); flex: none; }
  .tgl[aria-expanded="true"] :global(svg) { transform: none; }
  .cancan { display: grid; grid-template-columns: repeat(2, minmax(0, 1fr)); gap: 10px; min-width: 0; }
  .cc { min-width: 0; font-size: 12px; color: var(--fg-2); }
  .cch { display: flex; align-items: center; gap: 5px; font-weight: 600; font-size: 11.5px; margin-bottom: 3px; }
  .cc.yes .cch { color: var(--ok); } .cc.no .cch { color: var(--bad); }
  .cc ul { margin: 0; padding-left: 16px; display: flex; flex-direction: column; gap: 2px; line-height: 1.4; }
  .cc li { overflow-wrap: anywhere; }
  .cli { display: flex; flex-direction: column; gap: 4px; min-width: 0; }
  .clh { font-size: 11px; color: var(--fg-3); text-transform: uppercase; letter-spacing: .05em; padding-top: 2px; }
  .tl { list-style: none; margin: 0; padding: 0; display: flex; flex-direction: column; gap: 3px; font-size: 11.5px; color: var(--fg-2); }
  .tl li { overflow-wrap: anywhere; } .tl b { font-weight: 500; color: var(--fg-1); font-size: 11px; }
  .chipline { margin: 0; font-size: 11px; color: var(--fg-2); line-height: 1.6; overflow-wrap: anywhere; }
  .files { list-style: none; margin: 0; padding: 0; display: flex; flex-direction: column; gap: 8px; min-width: 0; }
  .fl { display: flex; flex-direction: column; gap: 4px; min-width: 0; }
  .flh { display: flex; align-items: center; gap: 4px 8px; flex-wrap: wrap; min-width: 0; font-size: 11.5px; }
  .fp { font-size: 11.5px; color: var(--fg-1); overflow-wrap: anywhere; min-width: 0; }
  /* the name of a room, whatever it is called: the way to it */
  .fl > .lnk { align-self: flex-start; max-width: 100%; white-space: normal; text-align: left; font-size: 12px; color: var(--accent); }
  .example { margin: 0; font-size: 11.5px; line-height: 1.45; color: var(--fg-3); font-style: italic; overflow-wrap: anywhere; }
  .plain { margin: 0; font-size: 12px; line-height: 1.45; color: var(--fg-2); overflow-wrap: anywhere; }
  [data-voice-text] .plain { margin: 10px 0 4px; }
  .srv { list-style: none; margin: 0; padding: 0; display: flex; flex-direction: column; gap: 4px; font-size: 12px; color: var(--fg-2); }
  .srv li { display: flex; align-items: center; gap: 6px; flex-wrap: wrap; min-width: 0; overflow-wrap: anywhere; }
  .dday { display: flex; flex-direction: column; gap: 3px; min-width: 0; }
  .dl { list-style: none; margin: 0; padding: 0 0 0 20px; display: flex; flex-direction: column; gap: 3px; min-width: 0; }
  .dl li { display: flex; align-items: baseline; gap: 7px; font-size: 12px; line-height: 1.4; color: var(--fg-2); min-width: 0; flex-wrap: wrap; }
  .dl .num { flex: none; width: 34px; font-size: 11.5px; }
  .dtx { flex: 1 1 160px; min-width: 0; overflow-wrap: anywhere; }
  .dtx b { font-weight: 500; color: var(--fg-1); }
  .from { flex: none; font-size: 10.5px; padding: 0 6px; border-radius: 999px; border: 1px solid var(--line-2); color: var(--fg-3); }
  .from.owner { color: var(--accent); border-color: rgb(var(--accent-rgb) / .35); }
  .ownline { margin: 0; font-size: 11.5px; color: var(--fg-3); line-height: 1.45; overflow-wrap: anywhere; }
  .lnk { display: inline; height: auto; min-height: 0; padding: 0; border: 0; background: transparent; color: var(--accent); font: inherit; text-decoration: underline; text-underline-offset: 2px; cursor: pointer; }
  .prop { display: flex; flex-direction: column; gap: 6px; padding: 10px 12px; border: 1px solid rgb(var(--accent-rgb) / .45); border-radius: var(--r-2); background: var(--accent-soft); min-width: 0; }
  .ph { display: flex; align-items: center; gap: 7px; font-size: 12.5px; min-width: 0; flex-wrap: wrap; }
  .ph :global(svg) { color: var(--accent); flex: none; }
  .ph b { font-weight: 600; min-width: 0; overflow-wrap: anywhere; }
  .pt { margin: 0; font-size: 12.5px; color: var(--fg-1); line-height: 1.45; overflow-wrap: anywhere; min-width: 0; }
  /* a held entry: the proposal's card, its mark in the warning colour; what it looks like keeps each part whole */
  .prop.held .ph :global(svg) { color: var(--warn); }
  .held-why .why { display: inline-block; max-width: 100%; }
  /* a flagged proposal: the warning sign, and what it looks like in the warning tone */
  .prop.flagged .ph :global(svg) { color: var(--warn); }
  .prop.flagged .held-why { color: var(--warn); }
  /* "entries are screened": a quiet line of "Working rules", its mark green while the screening is on */
  .screen-line { margin: 0; }
  .chat-too { padding-top: 2px; }
  /* "Show it whole": the start text as it is put together, a margin of its source's colour on each piece */
  .whole { display: flex; flex-direction: column; gap: 6px; min-width: 0; }
  .wp { border-left: 3px solid var(--src); padding: 2px 0 2px 8px; min-width: 0; }
  .wp[data-piece="hidden"] { border-left-style: dashed; }
  .wk { display: block; font-size: 10.5px; font-weight: 600; letter-spacing: .04em; color: var(--fg-3); }
  .wp pre { margin: 0; font-family: var(--mono); font-size: 10.5px; line-height: 1.5; color: var(--fg-2); white-space: pre-wrap; overflow-wrap: anywhere; }
  @container sbody (max-width: 250px) { .cancan { grid-template-columns: minmax(0, 1fr); } }
  @media (pointer: coarse) {
    .st { min-height: 44px; padding: 10px 0; font-size: 14px; }
    .tgl, .whole-btn, .sl-act button { min-height: 44px; }
    .swl { min-height: 44px; font-size: 13px; }
    .cv-seg button { min-height: 44px; padding: 0 14px; font-size: 13px; }
    .sw-note { padding-left: 52px; }
    .lnk { padding: 10px 4px; }
  }
</style>
