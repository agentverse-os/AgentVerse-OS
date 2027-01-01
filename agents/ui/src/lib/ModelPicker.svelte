<script module lang="ts">
  import type { Adapter } from './adapters';
  import type { AccountLimits, Caps, ModelPrice } from './api';
  import type { EngineLeft, EngineNext } from './engineNext';
  /** What the owner changed in the picker, handed to the composer when the picker closes: only the settings that differ
   *  from what the conversation has. The composer sends them in this order — the account first (the core restarts the
   *  process with the same history), then the model, the effort, the speed. */
  export interface PickChange { /** another engine for this chat, with what it runs on there; null — its own again, the choice that waited is off */ engine?: PickStart | null; account?: string | null; model?: { value: string | null; context: number | null }; effort?: string | null; tier?: string | null }
  /** A model of another engine (`account` '' — the gate of the project, an id — that account): this chat goes to it with its next message, or a new one starts
   *  on it — where the adapter cannot change an engine, and where the owner asks for that. */
  export interface PickStart { engine: string; account: string; model: string | null; context: number | null; effort: string | null }
  export interface ModelPickerProps {
    project: string;
    adapter: Adapter;
    caps: Caps | null;
    /** what the core reports now */
    model: string | null; effort: string | null; tier: string | null; account: string | null;
    /** the conversation has turns: a chat without one takes another engine by giving way to a new chat of it */
    started: boolean;
    /** a turn is running: a change of the route restarts the process and so cuts it */
    working: boolean;
    /** a worker of a bot and the like: only the conversation's own engine is offered */
    fixedEngine: boolean;
    /** a model of another engine is taken by this chat, with its next message; false — it opens a new chat (an adapter from before) */
    canSwitch: boolean;
    /** a new chat of that engine may be opened from here (not from a chat of a bot: a chat made here would be no chat of the bot) */
    canNew: boolean;
    /** the choice that waits already */
    next: EngineNext | null;
    /** the engine just left: a return to it costs no retelling */
    left: EngineLeft | null;
    /** why the chat cannot go to that engine, in words, where the app knows it by itself (a dispatcher); '' — the adapter judges, in its own words */
    refused: (engine: string) => string;
    /** of a bot's chat: that it is checked otherwise there; '' — it is not */
    warn: (engine: string) => string;
    /** the model of a step of a workflow — there is no chat here, and no word of one is said. A chat passes nothing */
    of?: 'step';
    /** beside the anchor and not over it — under it where there is room, else above: the row of a card must stay in sight. A chat passes nothing */
    near?: true;
    anchor: HTMLElement | null;
    focus: 'search' | 'effort';
    ask: number;
    facts: { limits: Record<string, AccountLimits>; prices: Record<string, ModelPrice>; loadLimits(ids: string[]): Promise<void>; loadPrices(): Promise<void> };
    apply: (change: PickChange) => Promise<void>;
    startOn: (start: PickStart) => Promise<void>;
    toAccounts: () => void;
    /** The picker leaves its way to close here: closed through it, it hands over what was chosen (the chip pressed again). */
    control: { finish: (() => void) | null };
    onclose: (change: PickChange | null) => void;
  }
</script>

<script lang="ts">
  // The model picker: one window for what a conversation thinks with — the engine, the route, the model, how hard and how
  // fast. The list is grouped by route, because a model is reached here by a subscription of the engine, a key, or the
  // gate of the project, and the route says who pays; a row is a model on a route. Nothing is sent while the window is
  // open: what differs from the conversation is sent when it closes, so walking the list and dragging the slider leave
  // one line per setting in the conversation, and a route is switched once.
  import { onMount, tick, untrack } from 'svelte';
  import { t } from './i18n';
  import Icon from './Icon.svelte';
  import { modalLayer } from './ui/dialog';
  import { safeInsets } from './safeArea';
  import { fold } from './fold.svelte';
  import { ADAPTERS } from './adapters';
  import { data, accountsFor, modelsFor, engineTitle, engineIcon, money } from './state.svelte';
  import type { Account, GateModel } from './api';
  import { ULTRACODE, effortStops, nearestLevel, routeKind, channelOf, winText, priceText, ownRows, listedRows, gateRow, gateTree, tightest, parseQuery, matches, type PickRow, type RouteKind , DSH_KEY_MODELS } from './modelPick';

  let { project, adapter, caps, model, effort, tier, account, started, working, fixedEngine, canSwitch, canNew, next, left, refused, warn, of, near, anchor, focus, ask, facts, startOn, toAccounts, control, onclose }: ModelPickerProps = $props();

  const SHEET = '(max-width: 599px), (pointer: coarse) and (max-width: 1099px), (max-height: 520px)';
  const media = typeof matchMedia === 'function' ? matchMedia(SHEET) : null;
  const lowMedia = typeof matchMedia === 'function' ? matchMedia('(max-height: 520px)') : null;
  const wideMedia = typeof matchMedia === 'function' ? matchMedia('(min-width: 600px)') : null;
  let sheet = $state(media?.matches ?? false);
  let low = $state(lowMedia?.matches ?? false);
  let wide = $state(wideMedia?.matches ?? true);
  // A low screen that is wide — a phone on its side, the lower half of a folded one: the list on the left, what is set for
  // it on the right. A low narrow one — a phone with its keyboard up — keeps one column and gives up the note under the
  // controls: two columns there would leave the list a strip.
  const two = $derived(sheet && wide && (low || fold.span === 'tabletop'));
  const tight = $derived(sheet && low && !wide);

  /** A finger, whatever the width: a wide tablet gets the popover, and the keyboard must not come up there by itself either. */
  const coarse = typeof matchMedia === 'function' && matchMedia('(pointer: coarse)').matches;
  let root = $state<HTMLDivElement | undefined>(undefined);
  let listEl = $state<HTMLDivElement | undefined>(undefined);
  let qEl = $state<HTMLInputElement | undefined>(undefined);
  let rangeEl = $state<HTMLInputElement | undefined>(undefined);

  // ---- what is chosen (nothing of it is sent until the window closes)
  const mine = untrack(() => adapter.id);
  const mineKey = untrack(() => (of === 'step' ? 'mk.engineStep' : 'mk.engineMine'));
  /** what the chat is on, or — while a choice of another engine waits — what it goes to: the window opens on it and follows it */
  const has = () => (next ? { engine: next.agent, route: next.account ?? 'gate', model: next.model, context: null as number | null } : { engine: mine, route: account ?? 'gate', model: model ?? null as string | null, context: null as number | null });
  /** …and how hard it thinks there: a level of one engine is no level of another */
  const levelIn = (engine: string) => (engine === mine ? effort : next?.agent === engine ? next.effort : null) ?? null;
  let eng = $state(untrack(() => next?.agent ?? adapter.id));        // the engine looked at
  let sel = $state(untrack(has));
  const effort0 = untrack(() => levelIn(sel.engine));
  let wish = $state<string | null>(effort0 && effort0 !== ULTRACODE ? effort0 : null);
  let wishUltra = $state(effort0 === ULTRACODE);
  let wishTier = $state<string | null>(untrack(() => tier ?? null));
  let touched = $state({ model: false, route: false, effort: false, tier: false });
  let q = $state('');
  let accOpen = $state<string | null>(null);                          // the kind of route whose accounts are unfolded
  let accPick = $state<Record<string, string>>({});                   // `${engine}:${kind}` → the account shown for it
  let allOpen = $state<boolean | null>(null);                         // "All models" of the gate; null — as the choice needs
  let specialOpen = $state(false);
  let busy = $state(false);
  let error = $state('');

  // The conversation may be changed elsewhere while the window is open — from another device, by the engine itself, by a
  // slash command. What the owner has not chosen here follows it; what they have chosen stays theirs.
  const now0 = () => ({ ...has(), effort: levelIn(next?.agent ?? mine), tier: tier ?? null });
  let known = untrack(now0);
  $effect(() => {
    const now = now0();
    untrack(() => {
      // (a choice of another engine made, changed or taken back elsewhere is followed as a whole — its level with it)
      const other = now.engine !== known.engine;
      if ((other || now.model !== known.model || now.route !== known.route) && !touched.model && !touched.route) {
        const was = sel.engine; sel = { engine: now.engine, route: now.route, model: now.model, context: null };
        if (was !== now.engine) { eng = eng === was ? now.engine : eng; touched.effort = false; touched.tier = false; wishTier = now.engine === mine ? now.tier : null; }
      }
      if (sel.engine === now.engine && (other || now.effort !== known.effort) && !touched.effort) { wish = now.effort && now.effort !== ULTRACODE ? now.effort : null; wishUltra = now.effort === ULTRACODE; }
      if (now.tier !== known.tier && !touched.tier && sel.engine === mine) wishTier = now.tier;
      known = now;
    });
  });

  // ---- what there is to choose from
  const hostWs = $derived(data.project(project)?.kind === 'host');    // an owner's server keeps no accounts: the gate only
  const catalog = $derived<GateModel[]>(data.gateCatalog[project] ?? []);
  const say = { get default() { return t('agents.modelDefault'); }, context: (id: string) => data.contextOf(id) };
  const engines = $derived.by(() => {
    const installed = (data.engines[project] ?? []).filter(e => e.installed && ADAPTERS[e.id]).map(e => e.id);
    // (a workspace that does not run cannot say what is installed in it: a step may be given any engine then — the service says so when it is not there)
    const any = of === 'step' && !data.engines[project] && data.project(project)?.status !== 'running';
    const ids = fixedEngine ? [mine] : [mine, ...(any ? Object.keys(ADAPTERS) : installed).filter(id => id !== mine)];
    return ids.map(id => ({ id, title: ADAPTERS[id]?.name ?? engineTitle(id), icon: engineIcon(id) }));
  });
  type Group = { kind: RouteKind; route: string; accounts: Account[]; account: Account | null; rows: PickRow[] };
  const blockedAcc = (a: Account | null) => !!a && (!!data.accountsBlocked[a.id] || !!a.needs_login);
  function groupsOf(engine: string): Group[] {
    const own = engine === mine ? ownRows(engine, caps, say) : listedRows(modelsFor(engine, project), catalog, say);
    const out: Group[] = [];
    const accs = hostWs ? [] : accountsFor(engine);
    // DeepSeek Harness names different models on its routes: its own on a DeepSeek key, the gate's through the gate. The
    // list its conversation reports is the list of the route it runs on; the other route gets the list of its own —
    // DeepSeek's models, or the chat models of the gate
    const here: RouteKind | null = engine === mine ? routeKind(accs.find(a => a.id === account) ?? null) : null;
    const rowsOn = (kind: RouteKind): PickRow[] => (engine !== 'dsh' || kind === here ? own : kind === 'api_key' ? listedRows(DSH_KEY_MODELS, catalog, say) : listedRows(modelsFor(engine, project), catalog, say));
    for (const kind of ['subscription', 'api_key', 'proxy'] as const) {
      const list = accs.filter(a => routeKind(a) === kind); if (!list.length) continue;
      const shown = list.find(a => a.id === accPick[`${engine}:${kind}`]) ?? (engine === sel.engine ? list.find(a => a.id === sel.route) : undefined) ?? list.find(a => !blockedAcc(a)) ?? list[0];
      out.push({ kind, route: shown.id, accounts: list, account: shown, rows: rowsOn(kind) });
    }
    out.push({ kind: 'gate', route: 'gate', accounts: [], account: null, rows: rowsOn('gate') });
    return out;
  }
  const groups = $derived(groupsOf(eng));
  const tree = $derived(gateTree(catalog));

  // ---- the model chosen and what it can do
  /** the engine chosen, and what is known of it: the chat's own by its adapter, another one's by the general lists alone */
  const who = $derived(sel.engine); const away = $derived(who !== mine);
  const whoA = $derived(away ? ADAPTERS[who] ?? adapter : adapter); const whoCaps = $derived(away ? null : caps);
  const ownMine = $derived(away ? listedRows(modelsFor(who, project), catalog, say) : ownRows(mine, caps, say));
  const curRow = $derived(ownMine.find(r => r.value === sel.model) ?? null);
  // the gate lists the whole proxy under "All models"; it opens by itself when the model chosen is one of those and not of
  // the engine's own list
  const allShown = $derived(allOpen ?? (eng === who && sel.route === 'gate' && sel.model !== null && !curRow && catalog.some(m => gateRow(m, who).value === sel.model)));
  const curName = $derived.by(() => { if (curRow) return curRow.value === null && curRow.hint ? `${curRow.label} · ${curRow.hint}` : curRow.label; const g = catalog.find(m => gateRow(m, who).value === sel.model); return g ? gateRow(g, who).label : (sel.model ?? t('agents.modelDefault')); });
  const hasEffort = $derived((whoCaps?.features?.effort ?? true) && whoA.efforts(whoCaps).length > 0);
  // the engine's catalogue names the levels of a model; where it is silent — a model of the proxy — the engine's own list
  const levels = $derived(!hasEffort ? [] : curRow?.efforts ?? whoA.efforts(whoCaps).map(e => e.value));
  const stops = $derived(effortStops(levels).stops);
  const canUltra = $derived(who === 'claude' && (levels.includes(ULTRACODE) || levels.includes('xhigh')) && whoA.efforts(whoCaps).some(e => e.value === ULTRACODE));
  const hasUltra = $derived(who === 'claude' && whoA.efforts(whoCaps).some(e => e.value === ULTRACODE));
  const ultra = $derived(wishUltra && canUltra);
  const level = $derived(nearestLevel(stops, wish));
  const effortNow = $derived(ultra ? ULTRACODE : level);
  const defLevel = $derived(curRow?.defEffort ?? whoCaps?.default_effort ?? null);
  // the speed: Codex — the service tiers of the model, Claude Code — its fast mode where the model has it
  const tiers = $derived.by((): { id: string; name: string; description?: string }[] => {
    if (away) return [];   // (the speeds of another engine's models are its own CLI's word)
    if (mine === 'codex') return curRow?.tiers ?? (curRow ? [] : caps?.tiers ?? []);
    if (mine === 'claude' && caps?.features?.fast) return curRow?.fast ? [{ id: 'fast', name: t('mk.fast') }] : [];
    return [];
  });
  // Claude Code may take the setting and still leave fast mode off (the adapter learns it from the first turn and stops
  // offering it, `features.fast_reason`): the chip stays, switched off, and says the CLI's reason
  const fastRefused = $derived(!away && mine === 'claude' && !caps?.features?.fast && !!caps?.features?.fast_reason && caps.features.fast_reason !== 'sdk_opt_in_required' && (caps?.models ?? []).some(m => m.fast === true) ? caps.features.fast_reason : '');
  const hasTiers = $derived(away ? false : mine === 'codex' ? (caps?.models ?? []).some(m => (m.tiers ?? []).length > 0) || (caps?.tiers ?? []).length > 0 : mine === 'claude' && (!!caps?.features?.fast || !!fastRefused));
  const tierNow = $derived(wishTier && tiers.some(x => x.id === wishTier) ? wishTier : null);
  const hintOf = (l: string) => caps?.effort_hints?.[l] || t('eff.' + l);

  // ---- a route and how it stands
  const kindWord = (k: RouteKind) => t('mk.kind.' + k);
  function limitOf(a: Account | null): { text: string; pct: number; lvl: '' | 'warn' | 'bad' } | null {
    if (!a) return null;
    if (a.needs_login) return { text: t('mk.needsLogin'), pct: 0, lvl: 'bad' };
    const w = tightest(facts.limits[a.id]); const out = !!data.accountsBlocked[a.id];
    if (!w) return out ? { text: t('mk.limitHit'), pct: 100, lvl: 'bad' } : null;
    const pct = Math.round(w.used_pct);
    return { text: out || pct >= 100 ? [t('mk.limitHit'), resetIn(w.resets_at)].filter(Boolean).join(' · ') : [winName(w), `${pct}%`, resetIn(w.resets_at)].filter(Boolean).join(' · '), pct, lvl: out || pct >= 100 ? 'bad' : pct >= 80 ? 'warn' : '' };
  }
  const winName = (w: { id: string; window_mins?: number | null; label?: string | null }) => w.id === 'five_hour' || w.window_mins === 300 ? t('lim.fiveHour') : w.id === 'seven_day' || w.window_mins === 10080 ? t('lim.sevenDay') : w.id === 'seven_day_opus' ? t('lim.sevenDayOpus') : w.id === 'seven_day_sonnet' ? t('lim.sevenDaySonnet') : w.window_mins ? t('lim.hours', { n: Math.round(w.window_mins / 60) }) : (w.label ?? w.id);
  function resetIn(at?: string | null): string {
    const ms = at ? Date.parse(at) : NaN; if (!Number.isFinite(ms)) return '';
    const m = Math.round((ms - Date.now()) / 60000); if (m <= 0) return t('lim.resetNow');
    const d = Math.floor(m / 1440);
    return t('lim.resetIn', { t: d >= 2 ? t('mk.days', { n: d }) : m < 60 ? t('time.min', { n: m }) : m % 60 ? `${t('time.h', { n: Math.floor(m / 60) })} ${t('time.min', { n: m % 60 })}` : t('time.h', { n: Math.floor(m / 60) }) });
  }
  /** What a day cost through the gate, against the limit of the workspace when it has one. */
  const gateDay = $derived.by(() => {
    const spent = data.project(project)?.cost_today ?? 0;
    const lim = data.limits.filter(l => l.per_day > 0 && l.scope === project)[0] ?? null;
    return { text: lim ? t('mk.dayOf', { spent: money(spent), limit: money(lim.per_day) }) : t('mk.day', { spent: money(spent) }), pct: lim ? Math.min(100, spent / lim.per_day * 100) : -1, lvl: lim && spent >= lim.per_day ? 'bad' : lim && spent >= lim.per_day * 0.8 ? 'warn' : '' };
  });
  $effect(() => {
    // the windows of the subscriptions of the engine looked at; Antigravity's stand on the card of its account alone (modelPicker.svelte.ts)
    const ids = eng === 'antigravity' || hostWs ? [] : accountsFor(eng).filter(a => a.kind === 'subscription').map(a => a.id);
    untrack(() => { if (ids.length) void facts.loadLimits(ids); });
  });

  /** What to do about a route that is out. Its limit is reached: the pool takes over by itself when it has a free account
   *  (the core's failover moves a conversation on a limit only), else the same models are under the gate. Its sign-in
   *  expired: sign in again, the gate meanwhile. */
  const wayOut = (g: Group) => `${g.account?.needs_login ? t('mk.needsLoginNote') : t('mk.limitOut')} ${!g.account?.needs_login && g.account?.pool && g.accounts.some(a => a !== g.account && a.pool && !blockedAcc(a)) ? t('mk.limitPool') : t('mk.limitGate')}`;
  // ---- a row
  const isSel = (engine: string, g: Group, r: PickRow) => engine === sel.engine && g.route === sel.route && r.value === sel.model;
  const isOff = (engine: string, g: Group, r: PickRow) => blockedAcc(g.account) && !(engine === mine && g.route === (account ?? 'gate') && r.value === (model ?? null));
  const ctxOf = (r: PickRow, g: Group) => winText(r.context) || '';
  const costOf = (r: PickRow, g: Group) => (g.kind === 'subscription' ? '' : priceText(facts.prices, r.gate?.id ?? r.value));
  const kindNote = (r: PickRow) => (r.gate && (r.gate.kind ?? 'chat') !== 'chat' ? t('cmp.kind.' + r.gate.kind) : '');
  /** a model of another engine opens a new chat at once: the adapter is one from before, or nobody has spoken in this one — it gives way to the new one */
  const opensNew = $derived(!canSwitch || (!started && canNew));
  function choose(engine: string, g: Group, r: PickRow, lvl = '') {
    if (isOff(engine, g, r)) { error = wayOut(g); return; }
    error = '';
    if (engine !== mine) {
      if (opensNew) { start(engine, g, r, lvl); return; }
      const why = refused(engine); if (why) { error = why; return; }
    }
    // (a level of one engine is not a level of another: it goes with the engine)
    if (engine !== sel.engine) { const l = levelIn(engine); wish = l && l !== ULTRACODE ? l : null; wishUltra = l === ULTRACODE; wishTier = engine === mine ? tier ?? null : null; touched.effort = false; touched.tier = false; }
    sel = { engine, route: g.route, model: r.value, context: r.gate?.context ?? r.context ?? null }; touched.model = true; touched.route = true;
    if (lvl === ULTRACODE) { wishUltra = true; touched.effort = true; } else if (lvl) { wish = lvl; wishUltra = false; touched.effort = true; }
    // a row of the search: the list comes back with the choice in sight, and the keyboard stays in the window
    if (q) { q = ''; eng = engine; void tick().then(() => { showChosen(); if (!sheet && !coarse) qEl?.focus({ preventScroll: true }); else root?.focus({ preventScroll: true }); }); }
  }
  async function start(engine: string, g: Group, r: PickRow, lvl: string) {
    if (busy) return; busy = true;
    try {
      await startOn({ engine, account: g.account?.id ?? '', model: r.value, context: r.gate?.context ?? r.context ?? null, effort: lvl && lvl !== ULTRACODE ? lvl : null });
      finish();
    } catch (e) { error = e instanceof Error ? e.message : String(e); } finally { busy = false; }
  }
  /** "Open in a new chat": a new chat of the engine looked at — with the model and the level chosen for it here, else its own default on its first route that stands.
   *  This chat stays as it is: a choice made in this window goes with the window, one that waited before it stands */
  async function startNew() {
    if (busy) return; busy = true; const chosen = sel.engine === eng;
    const g = (chosen ? groups.find(x => x.route === sel.route) : undefined) ?? groups.find(x => !blockedAcc(x.account)) ?? groups[0];
    try { await startOn({ engine: eng, account: g.account?.id ?? '', model: chosen ? sel.model : null, context: chosen ? sel.context ?? windowOf() : null, effort: chosen && effortNow !== ULTRACODE ? effortNow ?? null : null }); if (!done) { done = true; onclose(null); } }
    catch (e) { error = e instanceof Error ? e.message : String(e); } finally { busy = false; }
  }
  function pickAccount(engine: string, g: Group, a: Account) {
    accPick[`${engine}:${g.kind}`] = a.id; accOpen = null;
    // the conversation was going to run on an account of this kind: now on this one
    if (engine === sel.engine && g.accounts.some(x => x.id === sel.route)) { sel = { ...sel, route: a.id }; touched.route = true; }
  }

  // ---- the search: models of every engine, by name, id, route and channel; a level as the last word
  const query = $derived(parseQuery(q, [...new Set([...adapter.efforts(caps).map(e => e.value), ULTRACODE])]));
  type Found = { engine: string; g: Group; r: PickRow; level: string; where: string };
  const found = $derived.by((): Found[] => {
    if (!query.words.length) return [];
    const out: Found[] = [];
    for (const e of engines) {
      for (const g of groupsOf(e.id)) {
        const routeWords = `${kindWord(g.kind)} ${g.account?.label ?? ''} ${g.kind === 'gate' ? 'gate' : ''}`;
        const rows: { r: PickRow; ch: string }[] = g.rows.map(r => ({ r, ch: '' }));
        // the whole proxy — for the engine of the conversation only, or every engine would repeat the catalogue; a model two
        // channels serve is one model for the engine, found once
        if (g.kind === 'gate' && e.id === mine) for (const c of tree.channels) for (const f of c.families) for (const m of f.models) { const r = gateRow(m, mine); if (!rows.some(x => x.r.value === r.value)) rows.push({ r, ch: c.title }); }
        for (const { r, ch } of rows) {
          if (!matches(query.words, r.label, r.value, r.gate?.id, e.title, e.id, routeWords, ch)) continue;
          if (query.level) { if (e.id !== mine) continue; const st = r.efforts ?? adapter.efforts(caps).map(x => x.value); if (!(query.level === ULTRACODE ? mine === 'claude' && (st.includes('xhigh') || st.includes(ULTRACODE)) : st.includes(query.level))) continue; }
          out.push({ engine: e.id, g, r, level: query.level, where: [e.title, kindWord(g.kind) + (g.accounts.length > 1 && g.account ? ` «${g.account.label}»` : ''), ch ? t('mk.channel', { title: ch }) : ''].filter(Boolean).join(' · ') });
          if (out.length >= 60) return out;
        }
      }
    }
    return out;
  });
  const foundEngines = $derived(new Set(found.map(f => f.engine)));

  // ---- the line under the controls: what the choice means, and what it costs the conversation
  const moved = $derived(!away && sel.route !== (account ?? 'gate'));
  // (its talk goes along — but Antigravity's, which lives in the home of its account: there the engine gets a retelling. An adapter from before restarts the chat,
  // and what comes of it is not promised)
  const movedWhat = $derived(!moved ? '' : t(`mk.${!canSwitch ? 'restart' : mine === 'antigravity' ? 'recap' : 'keep'}${routeKind(data.accounts.find(a => a.id === sel.route)) === routeKind(data.accounts.find(a => a.id === account)) && sel.route !== 'gate' ? 'Account' : 'Route'}`));

  // ---- closing: what differs from the conversation goes to the composer
  const windowOf = () => { const r = groupsOf(sel.engine).find(g => g.route === sel.route)?.rows.find(r => r.value === sel.model); return r?.gate?.context ?? r?.context ?? null; };
  const pick = (): PickStart => ({ engine: sel.engine, account: sel.route === 'gate' ? '' : sel.route, model: sel.model, context: sel.context ?? windowOf(), effort: effortNow ?? null });
  function change(): PickChange | null {
    if (away) { const p = pick(); const same = next && next.agent === p.engine && (next.account ?? '') === p.account && next.model === p.model && next.effort === p.effort; return same || !(touched.model || touched.route || touched.effort) ? null : { engine: p }; }
    const c: PickChange = {};
    if (next) c.engine = null;   // (its own engine chosen again: the choice that waited is taken back)
    if (moved) c.account = sel.route === 'gate' ? null : sel.route;
    if (touched.model && sel.model !== (model ?? null)) c.model = { value: sel.model, context: sel.context };
    // a level or a speed the new model lacks is not left set for it
    if ((touched.effort || c.model) && (effortNow ?? null) !== (effort ?? null)) c.effort = effortNow ?? null;
    if ((touched.tier || c.model) && (tierNow ?? null) !== (tier ?? null)) c.tier = tierNow ?? null;
    return Object.keys(c).length ? c : null;
  }
  // the chat went to another engine while the window was open (its message left the queue): the lists here are of an engine that is not its own any more
  $effect(() => { if (adapter.id !== mine) untrack(() => { if (!done) { done = true; onclose(null); } }); });
  let done = false;
  function finish() { if (done) return; done = true; onclose(change()); }

  // ---- keys
  const rowsIn = () => Array.from(listEl?.querySelectorAll<HTMLElement>('button') ?? []).filter(el => el.getClientRects().length > 0);
  const tabbables = () => Array.from(root?.querySelectorAll<HTMLElement>('button, input, [href], [tabindex]') ?? []).filter(el => el !== root && el.tabIndex >= 0 && !(el as HTMLButtonElement).disabled && el.getClientRects().length > 0);
  function keys(e: KeyboardEvent) {
    if (e.key === 'Escape') { e.preventDefault(); e.stopPropagation(); finish(); return; }
    const at = document.activeElement as HTMLElement | null;
    if (e.key === 'Tab') {
      const list = tabbables(); const first = list[0], last = list[list.length - 1];
      if (!first) { e.preventDefault(); root?.focus(); return; }
      if (e.shiftKey ? at === first || at === root : at === last) { e.preventDefault(); (e.shiftKey ? last : first).focus(); }
      return;
    }
    if (at === rangeEl) return;   // the slider keeps its own arrows
    if (e.key === 'ArrowDown' || e.key === 'ArrowUp') {
      const rows = rowsIn(); if (!rows.length) return;
      const i = rows.indexOf(at as HTMLElement); e.preventDefault();
      if (i < 0) (rows.find(r => r.getAttribute('aria-selected') === 'true') ?? rows[0]).focus();
      else if (e.key === 'ArrowUp' && i === 0) qEl?.focus();
      else rows[Math.max(0, Math.min(rows.length - 1, i + (e.key === 'ArrowDown' ? 1 : -1)))].focus();
      return;
    }
    if (e.key === 'Enter' && at === qEl && q.trim()) { const first = rowsIn().find(r => r.classList.contains('mk-row') && r.getAttribute('aria-disabled') !== 'true'); if (first) { e.preventDefault(); first.click(); } return; }
    // a letter typed anywhere in the window goes to the search
    if (e.key.length === 1 && e.key !== ' ' && !e.ctrlKey && !e.metaKey && !e.altKey && at !== qEl && !(at instanceof HTMLInputElement)) qEl?.focus();
  }
  function strayKeys(e: KeyboardEvent) {
    if (e.key !== 'Escape' && e.key !== 'Tab') return;
    const at = e.target instanceof Element ? e.target : null;
    if (!root || (at && root.contains(at))) return;
    if (at?.closest('[role="dialog"], [role="menu"]')) return;
    if (e.key === 'Escape') { e.preventDefault(); e.stopPropagation(); finish(); return; }
    const held = document.activeElement;
    if (sheet || !held || held === document.body) { e.preventDefault(); const list = tabbables(); (list[e.shiftKey ? list.length - 1 : 0] ?? root).focus(); }
  }

  // ---- the focus on opening, and the list on the route of the conversation
  function showChosen() {
    const list = listEl; if (!list) return;
    const cur = list.querySelector<HTMLElement>('.mk-row[aria-selected="true"]'); if (!cur) { list.scrollTop = 0; return; }
    let head: Element | null = cur; while (head && !head.classList.contains('mk-grp')) head = head.previousElementSibling;
    const y = (el: Element) => el.getBoundingClientRect().top - list.getBoundingClientRect().top + list.scrollTop;
    const top = head ? y(head) : 0, end = y(cur) + cur.offsetHeight;
    list.scrollTop = end - top <= list.clientHeight ? Math.max(0, top - 4) : end - list.clientHeight + 8;
  }
  $effect(() => {
    void ask; const where = untrack(() => focus);
    tick().then(() => {
      if (!root) return;
      showChosen();
      // by the mouse the search has the focus — typing filters at once; under a finger nothing is focused: a keyboard that
      // comes up by itself would cover half of the sheet
      if (where === 'effort' && rangeEl) rangeEl.focus({ preventScroll: true });
      else if (sheet || coarse) root.focus({ preventScroll: true }); else qEl?.focus({ preventScroll: true });
    });
  });
  $effect(() => { if (!sheet || !root) return; return modalLayer(root); });
  function outside(e: PointerEvent) {
    if (sheet) return;
    const at = e.target instanceof Element ? e.target : null;
    if (!at || root?.contains(at)) return;
    if (anchor?.contains(at) && at.closest('[data-model-picker]')) return;   // the chip decides for itself: pressed again it closes
    finish();
  }

  // ---- the popover: above the composer, inside the screen, on the page of its composer
  let spot = $state<{ left: number; top: number; height: number } | null>(null);
  let page = $state<{ left?: number; width?: number; height?: number } | null>(null);
  let flowT = 0;
  function flow() {
    if (!root) return;
    // (what is seen of the window: a keyboard over the page leaves `innerHeight` as it was)
    const vv = window.visualViewport; const seen = vv && vv.scale <= 1.05 ? Math.min(window.innerHeight, vv.height + vv.offsetTop) : window.innerHeight;
    const s = safeInsets(); const vw = document.documentElement.clientWidth - s.right, vh = seen - s.bottom;
    const rect = anchor?.isConnected ? anchor.getBoundingClientRect() : null; const box = rect && rect.width > 0 ? rect : null;
    if (sheet) {
      // on a foldable the sheet stands on the page the conversation is on, never across the fold
      // …and, folded like a table, on the lower half
      const next = fold.span === 'book' ? (box && box.left + box.width / 2 < fold.at + fold.size / 2 ? { left: s.left, width: fold.at - s.left } : { left: fold.at + fold.size, width: vw - fold.at - fold.size }) : fold.span === 'tabletop' ? { height: Math.max(240, window.innerHeight - fold.at - fold.size) } : null;
      if (JSON.stringify(next) !== JSON.stringify(page)) page = next;
      return;
    }
    const EDGE = 8, GAP = 6, TOP = EDGE + s.top, LEFT = EDGE + s.left;
    // (`near`: the larger side of the anchor, and no higher than it is while that leaves the list some rows)
    const under = near && box ? vh - EDGE - box.bottom - GAP : 0, over = near && box ? box.top - GAP - TOP : 0, below = !!near && !!box && (under >= 520 || under >= over);
    const height = Math.min(520, vh - TOP - EDGE, near && box ? Math.max(320, below ? under : over) : Infinity);
    const width = root.offsetWidth;
    const top = Math.max(TOP, Math.min(below && box ? box.bottom + GAP : (box ? box.top - GAP : vh - EDGE) - height, vh - EDGE - height));
    let lo = LEFT, hi = vw - EDGE;
    if (fold.span === 'book' && box) { if (box.left + box.width / 2 < fold.at + fold.size / 2) hi = Math.min(hi, fold.at - EDGE); else lo = Math.max(lo, fold.at + fold.size + EDGE); }
    const left = Math.max(lo, Math.min(box ? box.left + GAP : (vw - width) / 2, hi - width));
    if (!spot || spot.left !== left || spot.top !== top || spot.height !== height) spot = { left, top, height };
  }
  const queueFlow = () => { cancelAnimationFrame(flowT); flowT = requestAnimationFrame(flow); };
  const onScroll = (e: Event) => { if (!(e.target instanceof Node && root?.contains(e.target))) queueFlow(); };
  $effect(() => { void sheet; void fold.span; const a = anchor; if (!root) return; const ro = new ResizeObserver(queueFlow); if (a) ro.observe(a); untrack(flow); return () => ro.disconnect(); });

  // ---- the sheet: pulled down by the strip above the search
  let drag = $state<{ y: number; live: boolean } | null>(null);
  let dragFrom = 0, dragAt = 0, dragId = -1;
  function grab(e: PointerEvent) { if (!sheet || e.button > 0) return; dragId = e.pointerId; dragFrom = e.clientY; dragAt = e.timeStamp; drag = { y: 0, live: true }; (e.currentTarget as HTMLElement).setPointerCapture(e.pointerId); }
  function pull(e: PointerEvent) { if (drag?.live && e.pointerId === dragId) drag = { y: Math.max(0, e.clientY - dragFrom), live: true }; }
  function release(e: PointerEvent, cancelled = false) {
    if (!drag?.live || e.pointerId !== dragId) return;
    const y = drag.y, speed = y / Math.max(1, e.timeStamp - dragAt);
    if (!cancelled && (y > 96 || (y > 24 && speed > 0.6))) finish(); else drag = y ? { y: 0, live: false } : null;
  }

  onMount(() => {
    control.finish = finish;
    void facts.loadPrices(); void data.loadGateCatalog(project); if (!untrack(() => fixedEngine)) void data.loadEngines(project).catch(() => {});
    const onMedia = () => { sheet = media?.matches ?? false; low = lowMedia?.matches ?? false; wide = wideMedia?.matches ?? true; drag = null; queueFlow(); };
    media?.addEventListener('change', onMedia); lowMedia?.addEventListener('change', onMedia); wideMedia?.addEventListener('change', onMedia);
    // the keyboard of a touch screen takes the bottom of the window without resizing it: the popover keeps to what is seen
    window.visualViewport?.addEventListener('resize', queueFlow);
    window.addEventListener('pointerdown', outside, true);
    window.addEventListener('keydown', strayKeys, true);
    window.addEventListener('resize', queueFlow);
    window.addEventListener('scroll', onScroll, true);
    return () => {
      control.finish = null; cancelAnimationFrame(flowT);
      media?.removeEventListener('change', onMedia); lowMedia?.removeEventListener('change', onMedia); wideMedia?.removeEventListener('change', onMedia);
      window.visualViewport?.removeEventListener('resize', queueFlow);
      window.removeEventListener('pointerdown', outside, true);
      window.removeEventListener('keydown', strayKeys, true);
      window.removeEventListener('resize', queueFlow);
      window.removeEventListener('scroll', onScroll, true);
    };
  });
  const at = $derived(level ? stops.indexOf(level) + 1 : 0);
  function slide(e: Event) { const v = Number((e.currentTarget as HTMLInputElement).value); wish = v ? stops[v - 1] : null; wishUltra = false; touched.effort = true; }
</script>

{#snippet row(engine: string, g: Group, r: PickRow, f: Found | null)}
  {@const on = isSel(engine, g, r)}{@const off = isOff(engine, g, r)}{@const price = costOf(r, g)}{@const win = ctxOf(r, g)}
  <button class="mk-row" class:other={engine !== mine && opensNew} role="option" aria-selected={on} aria-disabled={off ? 'true' : undefined} data-eng={engine} data-route={g.route} data-kind={g.kind} data-model={r.value ?? ''} data-level={f?.level || undefined} onclick={() => choose(engine, g, r, f?.level ?? '')}>
    {#if f}<span class="mk-av"><Icon name={engineIcon(engine)} size="s" /></span>{/if}
    <span class="mk-tx"><span class="mk-name">{r.label}{#if f?.level}<span class="mk-lv"> · {f.level}</span>{/if}</span><span class="mk-desc">{[f?.where, off ? t('mk.limitHit') : (r.hint || kindNote(r))].filter(Boolean).join(' · ')}</span></span>
    <span class="mk-tags">{#if r.fast && engine === mine && mine === 'claude' && caps?.features?.fast || (r.tiers?.length ?? 0) > 0}<span class="mk-zap" title={t('mk.hasFast')}><Icon name="zap" size="s" /></span>{/if}{#if win}<span class="mk-tag ctx">{win}</span>{/if}{#if price}<span class="mk-tag num" title={t('mk.priceHint')}>{price}</span>{/if}</span>
    <span class="mk-mark">{#if on}<Icon name="check" size="s" />{:else if engine !== mine && opensNew}<Icon name="plus" size="s" />{/if}</span>
  </button>
{/snippet}

{#if sheet}<div class="mk-backdrop" role="presentation" style:opacity={drag ? Math.max(0.25, 1 - drag.y / 360) : undefined} onclick={finish}></div>{/if}
<div bind:this={root} class="model-picker" class:sheet class:pop={!sheet} class:two class:tight class:settle={!!drag && !drag.live} class:unplaced={!sheet && !spot} role="dialog" aria-modal={sheet ? 'true' : undefined} aria-label={t('mk.title')} tabindex="-1" data-engine={mine}
  style={sheet ? [page?.width !== undefined ? `left: ${page.left}px; right: auto; width: ${page.width}px; max-width: none; margin: 0` : '', page?.height !== undefined ? `height: ${page.height}px` : '', drag ? `transform: translateY(${drag.y}px)` : ''].filter(Boolean).join('; ') || undefined : spot ? `left: ${spot.left}px; top: ${spot.top}px; height: ${spot.height}px` : undefined}
  onkeydown={keys} ontransitionend={(e) => { if (e.target === root && drag && !drag.live) drag = null; }}>
  {#if sheet && !two}<div class="mk-grip" role="presentation" onpointerdown={grab} onpointermove={pull} onpointerup={release} onpointercancel={(e) => release(e, true)}><span class="mk-grab" aria-hidden="true"></span></div>{/if}
  <div class="mk-head">
    <Icon name="search" size="s" />
    <input bind:this={qEl} bind:value={q} class="mk-q" type="text" placeholder={t('mk.search')} aria-label={t('mk.searchLabel')} autocomplete="off" autocapitalize="off" spellcheck="false" enterkeyhint="search" />
    {#if q}<button class="mk-clear" aria-label={t('mk.clear')} onclick={() => { q = ''; qEl?.focus(); }}><Icon name="x" size="s" /></button>{/if}
    {#if sheet}<button class="mk-done" onclick={finish}>{t('mk.done')}</button>{:else}<kbd aria-hidden="true">Esc</kbd>{/if}
  </div>
  {#if error}<div class="mk-error" role="alert"><Icon name="alert" size="s" /><span>{error}</span></div>{/if}
  <div class="mk-mid">
    {#if engines.length > 1}
      <div class="mk-engs" role="tablist" aria-label={t('mk.engines')} aria-orientation={sheet ? 'horizontal' : 'vertical'}>
        {#each engines as e (e.id)}
          <button class="mk-eng" class:dim={query.words.length > 0 && !foundEngines.has(e.id)} role="tab" aria-selected={!query.words.length && e.id === eng} data-eng={e.id} title={e.id === mine ? t(mineKey, { name: e.title }) : e.title} aria-label={e.id === mine ? t(mineKey, { name: e.title }) : e.title} onclick={() => { eng = e.id; q = ''; accOpen = null; void tick().then(() => { if (eng === mine) showChosen(); else if (listEl) listEl.scrollTop = 0; }); }}>
            <span class="mk-av"><Icon name={e.icon} size="s" /></span><span class="mk-en">{e.title}</span>{#if e.id === mine}<i class="cur" aria-hidden="true"></i>{/if}
          </button>
        {/each}
      </div>
    {/if}
    <div bind:this={listEl} class="mk-list" role="listbox" aria-label={t('mk.models')} aria-busy={busy}>
      {#if query.words.length}
        {#each found as f (f.engine + '|' + f.g.route + '|' + (f.r.value ?? ''))}{@render row(f.engine, f.g, f.r, f)}{/each}
        {#if !found.length}<div class="mk-void">{t('mk.none', { q: q.trim() })}<br />{t('mk.noneHint')}</div>{/if}
      {:else}
        {#if eng !== mine && (of !== 'step' || refused(eng))}
          {@const why = canSwitch ? refused(eng) : ''}
          {@const said = !why && canSwitch ? warn(eng) : ''}
          <div class="mk-note" class:bad={!!why} role="note" data-note={why ? 'refused' : !started ? 'fresh' : canSwitch ? 'switch' : 'new'}>{why || t(!started ? 'mk.otherFresh' : !canSwitch ? 'mk.otherStarted' : left?.agent === eng ? 'mk.otherBack' : 'mk.otherSwitch', { cur: adapter.name, other: engineTitle(eng) })}{#if canSwitch && started && canNew}{' '}<button class="mk-new" disabled={busy} onclick={startNew}>{t('mk.newChat')}</button>{/if}{#if said}<div class="mk-warn" data-engine-warn><Icon name="alert" size="s" /> <span>{said}</span></div>{/if}</div>
        {/if}
        {#each groups as g (g.kind)}
          {@const lim = limitOf(g.account)}
          <div class="mk-grp" role="presentation" data-route={g.route} data-kind={g.kind}>
            <span class="mk-gh">{g.kind === 'gate' ? t('mk.gate') : kindWord(g.kind)}</span>
            {#if g.kind === 'gate'}<span class="mk-who">{t('mk.gateHow')}</span>
            {:else if g.accounts.length > 1}<button class="mk-acc" aria-expanded={accOpen === g.kind} aria-label={t('mk.accountPick', { label: g.account?.label ?? '' })} onclick={() => (accOpen = accOpen === g.kind ? null : g.kind)}><span class="ell">{g.account?.label}</span><Icon name="chevD" size="s" /></button>
            {:else}<span class="mk-who">{g.account?.label}</span>{/if}
            {#if g.kind === 'gate'}<span class="mk-rs {gateDay.lvl}">{#if gateDay.pct >= 0}<span class="mk-lim" aria-hidden="true"><i style="width: {Math.max(4, gateDay.pct)}%"></i></span>{/if}{gateDay.text}</span>
            {:else if lim}<span class="mk-rs {lim.lvl}">{#if lim.pct > 0}<span class="mk-lim" aria-hidden="true"><i style="width: {Math.max(4, Math.min(100, lim.pct))}%"></i></span>{/if}{lim.text}</span>
            {:else if g.kind !== 'subscription'}<span class="mk-rs">{t('mk.byTokens')}</span>{/if}
          </div>
          {#if accOpen === g.kind}
            <div class="mk-accs" role="group" aria-label={t('mk.accounts')}>
              {#each g.accounts as a (a.id)}
                {@const l = limitOf(a)}
                <button class="mk-arow" role="menuitemradio" aria-checked={a.id === g.route} data-account={a.id} onclick={() => pickAccount(eng, g, a)}>
                  <span class="mk-tx"><span class="mk-name">{a.label}</span>{#if l}<span class="mk-desc {l.lvl}">{l.text}</span>{/if}</span>
                  <span class="mk-tags">{#if a.pool}<span class="mk-tag">{t('pool.switch')}</span>{/if}</span>
                  <span class="mk-mark">{#if a.id === g.route}<Icon name="check" size="s" />{/if}</span>
                </button>
              {/each}
              <button class="mk-arow link" onclick={() => { finish(); toAccounts(); }}>{t('lim.chipAccounts')}</button>
            </div>
          {/if}
          {#if blockedAcc(g.account)}<div class="mk-note bad" role="note">{wayOut(g)}</div>{/if}
          {#each g.rows as r (r.value ?? '')}{@render row(eng, g, r, null)}{/each}
          {#if g.kind === 'gate' && tree.chat > 0}
            <button class="mk-all" aria-expanded={allShown} onclick={(e) => { const el = e.currentTarget; allOpen = !allShown; if (allOpen) void tick().then(() => { if (listEl) listEl.scrollTop += el.getBoundingClientRect().top - listEl.getBoundingClientRect().top - 4; }); }}><Icon name={allShown ? 'chevD' : 'chevR'} size="s" /><span class="mk-name">{t('mk.all', { n: tree.chat })}</span><span class="mk-desc">{t('mk.allHint')}</span></button>
            {#if allShown}
              {#each tree.channels as c (c.key)}
                <div class="mk-ch" role="presentation">{c.title} · {c.count}</div>
                {#each c.families as f (f.family)}
                  {#if f.family}<div class="mk-fam" role="presentation">{f.family}</div>{/if}
                  {#each f.models as m (m.id)}{@render row(eng, g, gateRow(m, eng), null)}{/each}
                {/each}
              {/each}
              {#if tree.specialCount}
                <button class="mk-special" aria-expanded={specialOpen} onclick={() => (specialOpen = !specialOpen)}><Icon name={specialOpen ? 'chevD' : 'chevR'} size="s" /><span class="mk-name">{specialOpen ? t('cmp.gateSpecialHide') : t('cmp.gateSpecialShow', { n: tree.specialCount })}</span><span class="mk-desc">{t('cmp.gateSpecialHint')}</span></button>
                {#if specialOpen}{#each tree.special as c (c.key)}<div class="mk-ch" role="presentation">{c.title} · {c.models.length}</div>{#each c.models as m (m.id)}{@render row(eng, g, gateRow(m, eng), null)}{/each}{/each}{/if}
              {/if}
            {/if}
          {/if}
        {/each}
      {/if}
    </div>
  </div>
  <div class="mk-foot">
    {#if hasEffort || hasTiers}
      <div class="mk-ctl">
        {#if hasEffort}
          <span class="mk-word" class:off={ultra || !stops.length}>{!stops.length ? '—' : ultra ? ULTRACODE : level ?? 'auto'}</span>
          {#if stops.length}
            <span class="mk-slider" class:off={ultra} style="--p: {at / stops.length}">
              <span class="mk-fill"></span>
              <span class="mk-dots" aria-hidden="true">{#each ['auto', ...stops] as s, i (s)}<i class:auto={i === 0}></i>{/each}</span>
              <input bind:this={rangeEl} class="mk-effort" type="range" min="0" max={stops.length} step="1" value={at} aria-label={t('mk.effort')} aria-valuetext={level ?? 'auto'} oninput={slide} />
            </span>
          {:else}<span class="mk-slider dead" aria-hidden="true"></span>{/if}
          {#if hasUltra}<button class="mk-ultra" aria-pressed={ultra} aria-disabled={canUltra ? undefined : 'true'} title={canUltra ? hintOf(ULTRACODE) : t('mk.noUltra', { model: curName })} onclick={() => { if (!canUltra) { error = t('mk.noUltra', { model: curName }); return; } error = ''; wishUltra = !ultra; touched.effort = true; }}>{ULTRACODE}</button>{/if}
        {/if}
        {#if hasTiers}
          {#each (tiers.length ? tiers : [{ id: '', name: t('mk.fast') }]) as x (x.id)}
            <button class="mk-fast" aria-pressed={!!x.id && tierNow === x.id} aria-disabled={x.id ? undefined : 'true'} data-tier={x.id} title={x.id ? (x.description || t('mk.fastOn')) : fastRefused ? t('mk.fastRefused', { reason: fastRefused }) : t('mk.noFast', { model: curName })} onclick={() => { if (!x.id) { error = fastRefused ? t('mk.fastRefused', { reason: fastRefused }) : t('mk.noFast', { model: curName }); return; } error = ''; wishTier = tierNow === x.id ? null : x.id; touched.tier = true; }}><Icon name="zap" size="s" />{tiers.length > 1 ? x.name : t('mk.fast')}</button>
          {/each}
        {/if}
      </div>
    {/if}
    <p class="mk-why" role="status">
      {#if away && started}<b>{t('eng.next', { engine: whoA.name })}</b>{' '}{:else if of === 'step' ? eng !== who && !query.words.length : eng !== mine && !query.words.length}{t(of === 'step' ? 'mk.inStep' : 'mk.inChat', { model: curName, engine: of === 'step' ? whoA.name : adapter.name })}{' '}{/if}
      {#if moved && started}<b>{movedWhat}</b>{#if working}{' '}{t('mk.restartBusy')}{/if}{' '}{/if}
      {#if !hasEffort}{t('mk.noEffortEngine', { engine: whoA.name })}
      {:else if !stops.length}{t('mk.noEffortModel', { model: curName })}
      {:else if ultra}<b>{ULTRACODE}</b> — {hintOf(ULTRACODE)}.
      {:else if level}<b>{level}</b> — {hintOf(level)}.{#if wish && level !== wish}{' '}{t('mk.nearest', { wish })}{/if}
      {:else}<b>auto</b> — {t('mk.auto')}{#if defLevel}{' '}{t('mk.autoDef', { level: defLevel })}{/if}.{/if}
      {#if tierNow}{' '}<b>{tiers.find(x => x.id === tierNow)?.name ?? t('mk.fast')}</b> — {tiers.find(x => x.id === tierNow)?.description || t('mk.fastOn')}.{/if}
    </p>
  </div>
</div>

<style>
  /* Above the whole app, as the "Mode" form is: the popover with the menus, the sheet and its backdrop above them. */
  .model-picker { position: fixed; z-index: 70; display: grid; grid-template-columns: minmax(0, 1fr); grid-template-rows: auto auto minmax(0, 1fr) auto; min-width: 0; color: var(--fg-1); background: var(--bg-2); border: 1px solid var(--line-2); box-shadow: var(--shadow-3); outline: none; overflow: hidden; }
  .model-picker.pop { width: min(580px, calc(100vw - 16px - var(--sal) - var(--sar))); border-radius: var(--r-3); animation: mk-pop var(--dur) ease-out; }
  .model-picker.unplaced { opacity: 0; animation: none; }
  .model-picker.sheet { z-index: 96; top: auto; left: 0; right: 0; bottom: 0; width: 100%; max-width: 600px; margin: 0 auto; height: min(680px, calc(min(100dvh, var(--app-h, 100dvh)) - env(safe-area-inset-top, 0px) - 44px)); padding: 0 env(safe-area-inset-right, 0px) env(safe-area-inset-bottom, 0px) env(safe-area-inset-left, 0px); border-bottom: 0; border-radius: 18px 18px 0 0; grid-template-rows: auto auto auto minmax(0, 1fr) auto; align-items: stretch; animation: mk-up .2s ease-out; }
  .model-picker.settle { transition: transform var(--dur) ease-out; }
  .mk-backdrop { position: fixed; inset: 0; z-index: 95; background: rgb(0 0 0 / .45); animation: mk-fade .2s ease-out; }
  @keyframes mk-pop { from { opacity: 0; transform: translateY(4px); } }
  @keyframes mk-up { from { opacity: 0; transform: translateY(32px); } }
  @keyframes mk-fade { from { opacity: 0; } }

  .mk-grip { display: grid; place-items: center; height: 18px; touch-action: none; cursor: grab; }
  .mk-grab { width: 40px; height: 4px; border-radius: 4px; background: var(--line-3); }
  .mk-head { display: flex; align-items: center; gap: 8px; min-width: 0; padding: 0 8px 0 14px; border-bottom: 1px solid var(--line-1); color: var(--fg-3); }
  .mk-q { flex: 1 1 auto; min-width: 0; height: 44px; padding: 0; border: 0; outline: 0; background: transparent; box-shadow: none; color: var(--fg-1); font: inherit; font-size: 14px; }
  .sheet .mk-q { height: 48px; font-size: 16px; }
  .mk-head kbd { flex: none; padding: 3px 5px; border: 1px solid var(--line-2); border-radius: 5px; font: 500 11px/1 inherit; color: var(--fg-3); }
  .mk-clear { flex: none; width: 32px; height: 32px; padding: 0; border-color: transparent; border-radius: 8px; background: transparent; color: var(--fg-2); }
  .mk-done { flex: none; height: 32px; padding: 0 10px; border: 0; background: transparent; color: var(--accent); font-weight: 600; }
  .mk-error { display: flex; align-items: flex-start; gap: 8px; max-height: 96px; margin: 8px 10px 0; padding: 8px 10px; overflow-y: auto; border: 1px solid rgb(242 109 109 / .35); border-radius: 8px; background: var(--bad-soft); font-size: 12.5px; line-height: 1.4; }
  .mk-error :global(svg) { flex: none; margin-top: 2px; color: var(--bad); }
  .mk-error span { min-width: 0; overflow-wrap: anywhere; }

  .mk-mid { display: grid; grid-template-columns: auto minmax(0, 1fr); min-height: 0; grid-row: 3; }
  .mk-engs { display: flex; flex-direction: column; gap: 4px; padding: 8px 6px; border-right: 1px solid var(--line-1); overflow: hidden auto; scrollbar-width: none; }
  .mk-eng { position: relative; flex: none; width: 44px; height: 44px; padding: 0; gap: 0; border: 0; border-radius: 12px; background: transparent; color: var(--fg-2); }
  .mk-eng[aria-selected="true"] { background: var(--bg-3); box-shadow: inset 0 0 0 1px var(--line-3); color: var(--fg-1); }
  .mk-eng.dim { opacity: .35; }
  .mk-av { display: grid; place-items: center; flex: none; width: 28px; height: 28px; border-radius: 9px; background: var(--bg-3); color: var(--fg-1); }
  .mk-row .mk-av { width: 24px; height: 24px; border-radius: 7px; }
  .mk-en { display: none; }
  /* the engine of this conversation: a dot at its mark */
  .mk-eng .cur { position: absolute; right: 4px; top: 4px; width: 7px; height: 7px; border-radius: 50%; background: var(--accent); box-shadow: 0 0 0 2px var(--bg-2); }
  .mk-list { min-width: 0; padding: 2px 6px 10px; overflow: hidden auto; overscroll-behavior: contain; container: mklist / inline-size; }

  /* the head of a group: the route, whose it is, and how it stands */
  .mk-grp { display: flex; align-items: center; gap: 2px 8px; min-width: 0; min-height: 34px; padding: 8px 8px 2px 10px; }
  .mk-grp:not(:first-child) { margin-top: 6px; border-top: 1px solid var(--line-1); }
  .mk-gh { flex: none; font-size: 11.5px; font-weight: 600; letter-spacing: .06em; text-transform: uppercase; color: var(--fg-2); }
  .mk-who { flex: 0 1 auto; min-width: 0; overflow: hidden; font-size: 12px; color: var(--fg-3); white-space: nowrap; text-overflow: ellipsis; }
  .mk-acc { flex: 0 1 auto; min-width: 0; height: 26px; gap: 3px; padding: 0 4px 0 8px; border: 1px solid var(--line-2); border-radius: 8px; background: transparent; color: var(--fg-2); font-size: 12px; }
  .mk-acc[aria-expanded="true"] { background: var(--bg-3); color: var(--fg-1); }
  .mk-acc .ell { min-width: 0; overflow: hidden; white-space: nowrap; text-overflow: ellipsis; }
  .mk-rs { display: inline-flex; align-items: center; gap: 7px; flex: none; margin-left: auto; font-size: 12px; font-variant-numeric: tabular-nums; color: var(--fg-3); white-space: nowrap; }
  .mk-lim { flex: none; width: 40px; height: 4px; overflow: hidden; border-radius: 4px; background: var(--bg-4); }
  .mk-lim i { display: block; height: 100%; border-radius: 4px; background: var(--fg-3); }
  .mk-rs.warn { color: var(--warn); } .mk-rs.warn .mk-lim i { background: var(--warn); }
  .mk-rs.bad { color: var(--bad); } .mk-rs.bad .mk-lim i { background: var(--bad); }

  /* a row: a model on a route. Names and descriptions are the engines' and the proxy's own text: a long word breaks anywhere */
  .mk-row, .mk-arow, .mk-all, .mk-special { display: flex; align-items: center; justify-content: flex-start; gap: 10px; width: 100%; height: auto; min-height: 44px; padding: 5px 8px 5px 10px; border: 0; border-radius: var(--r-2); background: transparent; color: var(--fg-1); text-align: left; white-space: normal; }
  .mk-row[aria-selected="true"] { background: var(--accent-soft); }
  .mk-row[aria-disabled="true"] { opacity: .5; }
  .mk-tx { display: flex; flex: 1 1 auto; flex-direction: column; gap: 1px; min-width: 0; }
  .mk-name { font-size: 13px; font-weight: 600; line-height: 1.3; overflow-wrap: anywhere; }
  .mk-lv { font-family: var(--mono); font-weight: 400; color: var(--accent); }
  .mk-desc { font-size: 11.5px; line-height: 1.35; color: var(--fg-3); overflow-wrap: anywhere; }
  .mk-desc.warn { color: var(--warn); } .mk-desc.bad { color: var(--bad); }
  .mk-tags { display: inline-flex; align-items: center; flex: none; gap: 4px; margin-left: auto; color: var(--fg-3); }
  .mk-tag { padding: 1px 5px; border: 1px solid var(--line-2); border-radius: 5px; font-size: 11px; font-variant-numeric: tabular-nums; color: var(--fg-3); white-space: nowrap; }
  .mk-zap { display: inline-grid; color: var(--warn); }
  .mk-mark { display: grid; place-items: center; flex: none; width: 16px; color: var(--accent); }
  .mk-row.other .mk-mark, .mk-row:not([aria-selected="true"]) .mk-mark { color: var(--fg-3); }
  @container mklist (max-width: 300px) { .mk-tag.ctx { display: none; } }
  /* "All models" of the gate and its special-purpose models: one line each, folded until asked */
  .mk-all, .mk-special { gap: 8px; min-height: 40px; margin-top: 2px; color: var(--fg-2); }
  .mk-all .mk-name, .mk-special .mk-name { flex: none; font-size: 12.5px; }
  .mk-all .mk-desc, .mk-special .mk-desc { flex: 1 1 auto; min-width: 0; text-align: right; }
  .mk-ch { padding: 10px 10px 2px; font-size: 11.5px; font-weight: 600; color: var(--fg-2); overflow-wrap: anywhere; }
  .mk-fam { padding: 4px 10px 0 18px; font-size: 11.5px; color: var(--fg-3); overflow-wrap: anywhere; }
  /* the accounts of a route, unfolded under its head */
  .mk-accs { margin: 4px 4px 6px; padding: 4px; border: 1px solid var(--line-2); border-radius: var(--r-2); background: var(--bg-1); }
  .mk-arow.link { min-height: 36px; color: var(--accent); font-size: 12.5px; }
  .mk-note { margin: 6px 4px 4px; padding: 8px 10px; border-radius: var(--r-2); background: var(--bg-3); color: var(--fg-2); font-size: 12.5px; line-height: 1.45; overflow-wrap: anywhere; }
  .mk-note.bad { margin-top: 2px; background: var(--bad-soft); color: var(--fg-1); }
  .mk-void { padding: 26px 14px; text-align: center; font-size: 12.5px; line-height: 1.5; color: var(--fg-3); overflow-wrap: anywhere; }

  .mk-warn { display: flex; align-items: flex-start; gap: 6px; margin-top: 4px; color: var(--warn-text, var(--warn)); } .mk-warn :global(svg) { flex: none; margin-top: 2px; } .mk-warn span { min-width: 0; }
  .mk-new { display: inline; height: auto; min-height: 0; padding: 0; border: 0; background: transparent; color: var(--accent-text, var(--accent)); font: inherit; font-weight: 600; text-align: left; white-space: normal; }
  .sheet .mk-new { display: block; min-height: 44px; }
  /* under the list: how hard, how fast, and one line of what that means */
  .mk-foot { display: grid; gap: 6px; min-width: 0; padding: 10px 12px; border-top: 1px solid var(--line-1); grid-row: 4; }
  .mk-ctl { display: flex; align-items: center; gap: 10px; min-width: 0; }
  .mk-word { flex: none; min-width: 9ch; font-family: var(--mono); font-size: 13px; font-weight: 600; }
  .mk-word.off { color: var(--fg-3); }
  .mk-slider { --thumb: 32px; position: relative; flex: 1 1 160px; min-width: 120px; height: 32px; border: 1px solid var(--line-2); border-radius: 999px; background: var(--bg-4); }
  .mk-slider.off { opacity: .5; } .mk-slider.dead { opacity: .4; }
  .mk-fill { position: absolute; top: -1px; bottom: -1px; left: -1px; width: calc(var(--p, 0) * (100% - var(--thumb) + 2px) + var(--thumb)); border-radius: 999px; background: rgb(var(--accent-rgb) / .24); pointer-events: none; }
  .mk-dots { position: absolute; top: 0; bottom: 0; left: calc(var(--thumb) / 2 - 4px); right: calc(var(--thumb) / 2 - 4px); display: flex; align-items: center; justify-content: space-between; pointer-events: none; }
  .mk-dots i { width: 6px; height: 6px; border-radius: 50%; background: var(--fg-3); }
  .mk-dots i.auto { background: transparent; box-shadow: inset 0 0 0 1.5px var(--fg-3); }   /* "auto" is not a level: a ring, not a dot */
  .mk-effort { position: absolute; inset: -1px; width: calc(100% + 2px); height: calc(100% + 2px); min-height: 0; margin: 0; padding: 0; border: 0; border-radius: 999px; background: transparent; box-shadow: none; -webkit-appearance: none; appearance: none; cursor: pointer; }
  .mk-effort::-webkit-slider-runnable-track { height: 100%; border: 0; background: transparent; }
  .mk-effort::-webkit-slider-thumb { -webkit-appearance: none; appearance: none; box-sizing: border-box; width: var(--thumb); height: var(--thumb); border: calc(var(--thumb) * .27) solid var(--bg-2); border-radius: 50%; background: var(--fg-1); box-shadow: 0 0 0 1px var(--line-3), var(--shadow-1); }
  .mk-effort::-moz-range-track { height: 100%; border: 0; background: transparent; }
  .mk-effort::-moz-range-thumb { box-sizing: border-box; width: var(--thumb); height: var(--thumb); border: calc(var(--thumb) * .27) solid var(--bg-2); border-radius: 50%; background: var(--fg-1); box-shadow: 0 0 0 1px var(--line-3); }
  .mk-ultra, .mk-fast { flex: none; height: 32px; gap: 5px; padding: 0 11px; border: 1px solid var(--line-2); border-radius: 10px; background: transparent; color: var(--fg-2); font-size: 12.5px; font-weight: 600; }
  .mk-ultra { font-family: var(--mono); font-weight: 500; }
  .mk-ultra[aria-pressed="true"], .mk-fast[aria-pressed="true"] { border-color: rgb(var(--accent-rgb) / .5); background: var(--accent-soft); color: var(--accent); }
  .mk-ultra[aria-disabled="true"], .mk-fast[aria-disabled="true"] { opacity: .45; }
  /* room for two lines is kept: the window does not jump when another level is chosen */
  .mk-why { min-height: 2.8em; margin: 0; font-size: 12px; line-height: 1.4; color: var(--fg-3); overflow-wrap: anywhere; }
  .mk-why b { font-weight: 600; color: var(--fg-2); }

  /* Under a finger: the engines are a row of chips with their names, the slider has a row to itself and is as wide as a
     thumb. `!important`: the rule of app.css that makes every button on a touch screen at least 44 px is important too. */
  .sheet .mk-mid { display: contents; }
  .sheet .mk-engs { flex-direction: row; gap: 6px; padding: 8px 10px; border-right: 0; border-bottom: 1px solid var(--line-1); overflow: auto hidden; grid-row: auto; }
  .sheet .mk-eng { width: auto; padding: 0 12px 0 7px; gap: 8px; border: 1px solid var(--line-1); border-radius: 12px; font-size: 13px; white-space: nowrap; }
  .sheet .mk-eng[aria-selected="true"] { border-color: var(--line-3); box-shadow: none; }
  .sheet .mk-en { display: inline; }
  .sheet .mk-eng .cur { right: auto; left: 29px; top: 6px; }
  .sheet .mk-list { grid-row: auto; }
  .sheet .mk-grp { flex-wrap: wrap; }
  .sheet .mk-rs { flex: 1 0 100%; margin-left: 0; }
  .sheet .mk-who { white-space: normal; }
  .sheet .mk-acc { height: 44px; padding: 0 8px 0 12px; }
  .sheet .mk-row, .sheet .mk-arow { min-height: 48px !important; }
  .sheet .mk-name { font-size: 14px; } .sheet .mk-desc { font-size: 12px; }
  .sheet .mk-foot { grid-row: auto; }
  .sheet .mk-ctl { flex-wrap: wrap; row-gap: 8px; }
  .sheet .mk-word { flex: 1 1 auto; }
  .sheet .mk-slider { --thumb: 44px; flex: 1 0 100%; order: 2; height: 44px; }
  .sheet .mk-ultra, .sheet .mk-fast { height: 44px; }
  .sheet .mk-clear, .sheet .mk-done { height: 44px; min-width: 44px; }
  .sheet .mk-why { min-height: 0; }
  /* a low narrow screen: the note under the controls gives its lines to the list */
  .tight .mk-why { display: none; }
  .tight .mk-engs { padding-top: 4px; padding-bottom: 4px; }
  /* a finger on a wide screen (a tablet keeps the popover): the same sizes as on the sheet */
  @media (pointer: coarse) {
    .pop .mk-slider { --thumb: 44px; height: 44px; }
    .pop .mk-ultra, .pop .mk-fast, .pop .mk-acc, .pop .mk-clear { height: 44px; min-width: 44px; }
    .pop .mk-row, .pop .mk-arow { min-height: 48px !important; } .pop .mk-new { display: block; min-height: 44px; }
  }
  /* A low screen: the list on the left, what is set for the chosen model on the right */
  .model-picker.sheet.two { max-width: 880px; height: calc(min(100dvh, var(--app-h, 100dvh)) - env(safe-area-inset-top, 0px) - 8px); grid-template-columns: minmax(0, 1fr) minmax(240px, 40%); grid-template-rows: auto auto minmax(0, 1fr); }
  .two .mk-head { grid-column: 1 / -1; }
  .two .mk-error { grid-column: 1 / -1; }
  .two .mk-engs, .two .mk-list { grid-column: 1; }
  .two .mk-foot { grid-column: 2; grid-row: 2 / 4; align-content: start; padding-top: 12px; border-top: 0; border-left: 1px solid var(--line-1); overflow: hidden auto; }
  .mk-row:focus-visible, .mk-arow:focus-visible, .mk-all:focus-visible, .mk-special:focus-visible { outline-offset: -2px; }
  .mk-effort:focus-visible { outline: 2px solid rgb(var(--accent-rgb) / .8); outline-offset: 2px; }
  @media (hover: hover) {
    .mk-row:not([aria-selected="true"]):hover, .mk-arow:hover, .mk-all:hover, .mk-special:hover, .mk-eng:hover, .mk-clear:hover { background: var(--bg-3); }
    .mk-ultra:hover, .mk-fast:hover, .mk-acc:hover { border-color: var(--line-3); }
  }
  @media (prefers-reduced-motion: reduce) { .model-picker, .mk-backdrop { animation: none; } .model-picker.settle { transition: none; } }
</style>
