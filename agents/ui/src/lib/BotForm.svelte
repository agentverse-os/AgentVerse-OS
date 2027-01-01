<!-- Creating and editing a bot: workspace, role and its personality, name, the mandatory avatar, the block "Bot engine" (the engine of the workspace's
     catalog, its model, the sign-in — the project's gate, an account that carries the engine, the pool — and the mode where the engine has a choice,
     else one line why not), "at a time" — how many of its conversations are in a turn at once —, workers, the options of its memory ("Memory and
     sleep"), which conversations of the workspace it sees ("Workspace conversations"), and folded away the effort and directory. The same form is the
     creation dialog and the "Settings" tab of a bot; on a narrow column its labels stand above the fields. A refusal of the service is shown next to the
     field it is about. The budget is a line of its own ("Budget task · conversation · day"): one worker ("$ per worker"), a conversation — what it
     spends without the owner's word (`budget_thread_usd`: shown, and sent, only to a service whose health names `thread_budget` — decided once and held
     while the form is open; a record without it — 0, no limit; a service that did not keep it is said at the field), the bot's day. A new bot opens with
     no limit in all three (0), as the service gives one that names none. The engines of the workers: chosen from the workspace's catalog — the engines
     that carry `worker` —, the first the default, only for a service whose health names `worker_engines` (decided once, as the budget of a
     conversation); what "ask / on their own" is on each chosen one, in the catalog's words (`checks`); a warning when none of them starts a worker for
     the bot as it is; an adapter from before — Claude Code only, said so, no choice. A new sign-in moves the bot's open conversations too — under
     "Sign-in" what came of it, by the edit's answer and then by the bot's record (`account_switch`, the frame `bots`), until it is over; a service from
     before (no `bot_account`) — that the new sign-in goes to a new conversation only, the open ones stay on the one before. The switch "Any installed
     engine" over the engines of the workers — on, a worker runs on any engine installed in the workspace, as a chat through "+": the engines that means
     now and which of them a worker gets when the bot names none; off, the checklist as it was. A new bot has it on and writes to the conversations of
     its workspace; a record shows what it has. Only for a service whose health names `worker_any` (decided once, as the engines of the workers). -->
<script module lang="ts">
  import { SvelteMap } from 'svelte/reactivity';
  import type { BotField, SignIn } from './bots';
  import { BUDGET_WORDS } from './i18n/said';
  import type { Switch } from './botLimits';
  import type { EngineSwitch } from './engineNext';
  import type { BotMemoryOptions, BotAccess } from './botContext';
  import type { AvUi } from './BotAvatarField.svelte';
  import type { ReqSwitch } from './botRequests';
  /** what the form edits (`requests_allowed` — the switches of the bot's requests its record has, botRequests.ts `switchesOf`) */
  export type Fields = { workspace: string; role: string; name: string; avatar: string; voice: string; agent: string; mode: 'dispatcher' | 'full'; max_threads: number; max_workers: number; budget_task_usd: number; budget_thread_usd: number; budget_day_usd: number; worker_mode: 'ask' | 'auto'; worker_engines: string[]; worker_any: boolean; model: string; effort: string; account: string; place: string; memory: BotMemoryOptions; access: Pick<BotAccess, 'conversations' | 'write'>; requests_allowed: Partial<Record<ReqSwitch, boolean>> };
  export type Money = 'budget_task_usd' | 'budget_thread_usd' | 'budget_day_usd';
  /** The state of a form: what is typed (`f`) and the record it was begun from (`base`, taken anew from the record as it changes), a new
   *  bot's personality, the sign-in, what the field of the avatar shows, the words at the fields and over the buttons, what was decided of
   *  the service's health, a save on its way and what it said of a new sign-in. */
  export type FormState = { f: Fields; base: string; soul: string; soulBase: string; signIn: SignIn; av: AvUi; errs: Partial<Record<BotField, string>>; badBudget: Money | null; said: BotField | null;
    threadBudget: boolean; decided: boolean; workerEngines: boolean; enginesDecided: boolean; enginesTouched: boolean; workerAny: boolean; anyDecided: boolean; busy: boolean; switchSaid: Switch | null; engineSaid: EngineSwitch | null; beforeSaved: boolean; wsMoved: string;
    /** the switch of the bot's requests a refusal of the service named (`requests_allowed.<switch>`); null — the group, or none */
    reqBad: ReqSwitch | null;
    /** a new bot's template: its id ('' — none), whether its job is switched on at once, the first message; `tplBase` — what it was begun from;
     *  `given` — the name and the avatar the template gave, while they are still its own */
    tpl: Tpl; tplBase: string; given: { name: string; avatar: string };
    /** the press of "Use this template…" or "Blank bot" the form has answered (`press`): a view made anew does not answer it twice; whether
     *  the service was known to have the templates when the form was made */
    press: number; tplKnown: boolean };
  export type Tpl = { id: string; jobOn: boolean; first: string };
  /** the key of the form of a new bot (the page "New bot"); a bot's form is keyed by its id */
  export const NEW_BOT = '+new';
  /** The forms' states, in the page's memory, by key (the state itself is kept here, not a copy beside it, so that a save or a picture on its
   *  way answers into it whatever view shows the form by then, and the mark of what is not saved is seen outside the form). One for a bot
   *  and one for a new bot. A view of a bot made anew — its workspace stopped or started, "Chat" and back, another bot and back, the view
   *  between a panel and the main area, another section and back — shows it as it was left. Kept while it differs from what it was begun
   *  from, while a save of it goes, or while a view shows it; a save, "Undo changes" (once no view shows it), the bot's removal, a new bot
   *  created or cancelled drop it; a reload of the page forgets it */
  const forms = new SvelteMap<string, FormState>();
  /** how many views show each form now */
  const shownBy = new Map<string, number>();
  /** what is typed differs from what it was begun from — a comparison, not a flag: a letter typed and erased is no change */
  const differs = (st: FormState) => JSON.stringify(st.f) !== st.base || st.soul !== st.soulBase || JSON.stringify(st.tpl) !== st.tplBase;
  /** the form of a bot (or of a new bot) has what is not saved: the mark at "Settings", at the panel's title, at "＋" */
  export function botDraftDirty(key: string): boolean { const st = forms.get(key); return !!st && differs(st); }
  /** the form of a new bot as it stands now, kept or shown: its workspace and its template (the window "Bot templates" opened from it) */
  export const newBotForm = (): { workspace: string; template: string; busy: boolean } | null => { const st = forms.get(NEW_BOT); return st ? { workspace: st.f.workspace, template: st.tpl.id, busy: st.busy } : null; };
  /** the state of a form for a view that is made: the one kept, or a new one — kept from the moment a view shows it (`shown`) */
  function formFor(key: string, make: () => FormState): FormState {
    const st = forms.get(key); if (st) return st;
    const made = $state(make()); return made;
  }
  /** A view shows the form: it is counted, and the state it has is the one kept (one dropped meanwhile — by the view before it, gone with
   *  nothing to keep — is kept again). Counted up and down by one effect of the view: a view gone before its effects ran is not counted at
   *  all, and a state made for it alone is never kept (it would be, were the count taken by the view's script and given back at its
   *  effect's end) */
  function shown(key: string, st: FormState) { if (!forms.has(key)) forms.set(key, st); shownBy.set(key, (shownBy.get(key) ?? 0) + 1); }
  /** a form left with nothing to keep goes: no view shows it, nothing differs, nothing is on its way */
  function settle(key: string) { const st = forms.get(key); if (st && !shownBy.get(key) && !differs(st) && !st.busy && !st.av.uploading) forms.delete(key); }
  function release(key: string) { const n = (shownBy.get(key) ?? 1) - 1; if (n > 0) shownBy.set(key, n); else { shownBy.delete(key); settle(key); } }
  /** the bot is removed (here), a new bot created or cancelled: its form goes with what is typed in it */
  export function forgetBotDraft(key: string) { forms.delete(key); }
  /** the bots that are there now (a list read whole): the forms of the others — removed on another device — go, unless a view shows one */
  export function pruneBotDrafts(alive: Set<string>) { for (const k of [...forms.keys()]) if (k !== NEW_BOT && !alive.has(k) && !shownBy.get(k)) forms.delete(k); }
  /** The record changed while the form is open or kept (another tab, a switch of "Memory", a sign-in that came through): what it was begun
   *  from is the new record; a field the owner did not touch (the same as before) shows the new value, one he touched stays his. `memory`
   *  and `access` field by field, as the save sends them */
  function rebase(st: FormState, rec: Fields, signInOf: (account: string) => SignIn) {
    const now = JSON.stringify(rec); if (now === st.base) return;
    const old = JSON.parse(st.base) as Fields; const same = (a: unknown, b: unknown) => JSON.stringify(a) === JSON.stringify(b);
    const f = st.f as Record<string, unknown>; const was = old as unknown as Record<string, unknown>; const to = rec as unknown as Record<string, unknown>;
    for (const k of Object.keys(to)) {
      if (k === 'memory' || k === 'access' || k === 'requests_allowed') { const cur = f[k] as Record<string, unknown>; const o = (was[k] ?? {}) as Record<string, unknown>; const n = to[k] as Record<string, unknown>; for (const kk of Object.keys(n)) if (same(cur[kk], o[kk])) cur[kk] = structuredClone(n[kk]); continue; }
      if (same(f[k], was[k])) f[k] = structuredClone(to[k]);
    }
    if (st.f.account === rec.account && st.signIn === signInOf(old.account)) st.signIn = signInOf(rec.account);
    st.base = now;
  }
</script>
<script lang="ts">
  import { untrack, tick } from 'svelte';
  import { ui, data, msg, modelsFor, engineTitle } from './state.svelte';
  import { agents, type Bot, type BotBody, type SessionInfo } from './api';
  import { parseAvatar, ROLES, roleLabel, roleSoul, errorField, GATE_ACCOUNT, signInOf, accountFits, botEngines, botModes } from './bots';
  import { t } from './i18n';
  import { toast } from './toast.svelte';
  import Icon from './Icon.svelte';
  import BotAvatarField, { avUiOf } from './BotAvatarField.svelte';
  import VoicePick from './VoicePick.svelte';
  import { talk } from './talk.svelte';
  import BotOptions from './BotOptions.svelte';
  import { radioKeys, leftGroup } from './radioKeys';
  import WakeSwitch from './WakeSwitch.svelte';
  import BotMessengers from './BotMessengers.svelte';
  import { memoryOptions, botAccess, flushPct } from './botContext';
  import { MAX_THREADS, maxThreads } from './botThreads';
  import { engineWorker, workerOf, knowsWorkers, enginesOf, startsOn, choiceOf, narrowingOf, losesConversation, modeWord, installedWorkers, anyEngines, WORKER_ENGINES, type Starts, type Narrowing } from './botWorkers';
  import { engineSwitchOf, switchOpen } from './engineNext';
  import { botEngine } from './botEngine.svelte';
  import { keepsTalk } from './botAdapter';
  import { adapterFor } from './adapters';
  import { switchOf, switchOwed, switchWords, switchTitle, latest, unswitchedName, unswitchedWhy } from './botLimits';
  import { switchesOf, switchOfField, SWITCHES } from './botRequests';
  // a tabletop: the cards scroll above the fold, the line of the buttons stands under it (app.css) — from the top of the form
  import { foldTop } from './fold.svelte';
  // a new bot of a service that names `bot_templates` is made from a template or from none — the field "template" stands where "role" stood, and
  // the card "What it is created with" has the template's job (off unless switched on) and the first message, which goes to the field of the new
  // chat for the owner to send
  import { BOT_TEMPLATES, templateOf, soulOf, freeName } from './botTemplates';
  import { keepFirst } from './botFirst';
  let { bot = null, workspace = null, template, press = 0, onbrowse, oncancel, ondone }: { bot?: Bot | null; workspace?: string | null; /** the template it is opened with: an id, null — none; undefined — as it was left */ template?: string | null; /** the number of the press that gave it */ press?: number; onbrowse?: () => void; oncancel?: () => void; ondone: (b: Bot, created: boolean) => void } = $props();
  const uid = $props.id();
  const EFFORTS = ['', 'low', 'medium', 'high', 'xhigh', 'max', 'ultracode'];
  const editing = untrack(() => !!bot);
  const running = $derived(data.running.filter(p => p.reachable !== false));
  // the form's own copy (its state, the module's script): a refresh of the list does not overwrite what is being typed
  /** the budgets of a new bot — of a worker, of a conversation, of the day: no limit (0, as the form says it), as the service
   *  gives one that names none (agents bots.rs `NEW_BUDGET`) */
  const NEW_BUDGET = 0;
  const fieldsOf = (b: Bot | null): Fields => ({
    // (a new bot: the workspace it is opened with while that one runs — the bot that was open's —, else the first that runs)
    workspace: b?.workspace ?? (workspace && data.running.some(p => p.name === workspace && p.reachable !== false) ? workspace : null) ?? data.running.find(p => p.reachable)?.name ?? data.running[0]?.name ?? '',
    // a new bot opens with hands; a bot saved earlier keeps its mode
    role: b?.role ?? 'coordinator', name: b?.name ?? '', avatar: b?.avatar ?? '', voice: b?.voice ?? '', agent: b?.agent || 'claude', mode: b?.mode ?? 'full',
    // a record of a service from before the bot's conversations has no "at a time": the form shows the default it would get
    max_threads: maxThreads(b),
    // (a new bot has no limit of money; a bot saved earlier keeps its numbers — a record without them reads as the service reads it)
    max_workers: b?.max_workers ?? 2, budget_task_usd: b ? (b.budget_task_usd ?? 1) : NEW_BUDGET, budget_day_usd: b ? (b.budget_day_usd ?? 5) : NEW_BUDGET, worker_mode: b?.worker_mode ?? 'auto',
    // a record without the budget of a conversation has no limit: 0, as the form says it
    budget_thread_usd: b ? (typeof b.budget_thread_usd === 'number' && Number.isFinite(b.budget_thread_usd) ? b.budget_thread_usd : 0) : NEW_BUDGET,
    // the engines of the workers: the record's list (one of a service from before has none — Claude Code alone, shown, and
    // not written until the owner changes it: an edit sends what changed); a new bot — its chat's engine, as the service
    // gives one that names none
    worker_engines: b ? enginesOf(b) : ['claude'],
    //  a worker on any installed engine: the record's — one made before it has none, the list alone —; a new bot gets it on only from
    // a service that knows it (`newBotAny`, below)
    worker_any: b ? b.worker_any === true : false,
    model: b?.model ?? '', effort: b?.effort ?? '', account: b?.account ?? '', place: b?.place ?? '',
    // a bot from an older service has no options: the form shows the defaults it would get
    memory: memoryOptions(b?.memory),
    // the scope and the write switch; the ticked conversations are the panel's (the form never sends them)
    access: (({ conversations, write }) => ({ conversations, write }))(botAccess(b?.access)),
    // the switches of the bot's requests its record has: a new bot gets the service's defaults — all on —, the form shows none
    requests_allowed: b ? switchesOf(b) : {},
  });
  /** the service's health names a field (decided once: see `knows` below) */
  const named = (feature: string): boolean | null => { const h = data.health; const list = h?.features; return Array.isArray(list) ? list.includes(feature) : h?.ok ? false : null; };
  /** A new bot of a service that knows `worker_any`: its workers on any installed engine, and it writes to the other conversations of
   *  its workspace. A service from before gives a new bot neither — the form starts as it did there */
  const newBotAny = (x: Fields) => { x.worker_any = true; x.access.write = true; };
  /** this form's key, and its state — kept, or made from the record (the form is made anew for another bot: BotSide's `{#key bot.id}`) */
  const key = untrack(() => (editing && bot ? bot.id : NEW_BOT));
  const st = untrack(() => formFor(key, () => {
    const fields = fieldsOf(bot); const f0 = fieldsOf(bot); const s0 = editing || named('bot_templates') === true ? '' : roleSoul('coordinator');
    // (a new bot made from no template: a label of its own, no word of the ready roles)
    if (!editing && named('bot_templates') === true) { fields.role = 'custom'; f0.role = 'custom'; }
    const tpl0: Tpl = { id: '', jobOn: false, first: '' }; const tb = named('thread_budget'); const we = named('worker_engines'); const wa = named('worker_any');
    if (wa === true && !editing) { newBotAny(fields); newBotAny(f0); }
    return { f: f0, base: JSON.stringify(fields), soul: s0, soulBase: s0, signIn: signInOf(fields.account), av: avUiOf(bot?.avatar), errs: {}, badBudget: null, said: null,
      threadBudget: tb === true, decided: tb !== null, workerEngines: we === true, enginesDecided: we !== null, enginesTouched: false, workerAny: wa === true, anyDecided: wa !== null, busy: false, switchSaid: null, engineSaid: null, beforeSaved: false, wsMoved: '', reqBad: null, tpl: { ...tpl0 }, tplBase: JSON.stringify(tpl0), given: { name: '', avatar: '' }, press: 0, tplKnown: named('bot_templates') === true };
  }));
  // ---- the template
  const templates = $derived(!editing && data.knows('bot_templates') === true);
  const tpl = $derived(templateOf(st.tpl.id));
  const jobs = $derived(data.knows('bot_jobs') === true);
  const names = () => data.bots.filter(b => b.workspace === st.f.workspace).map(b => b.name);
  /** The personality and the first message are the owner's own words now — not the texts of the template that stands in the form */
  const ownWords = () => { const x = templateOf(st.tpl.id); const same = (a: string, b: string) => !a.trim() || a.trim() === b.trim(); return !same(st.soul, x ? soulOf(x) : '') || !same(st.tpl.first, x?.first ?? ''); };
  /** The form takes a template (or none): its texts, and its name and avatar where they are not the owner's own. The owner's words are replaced
   *  only when he agrees */
  function take(id: string | null) {
    if (st.busy) return false;
    const x = templateOf(id); const f = st.f; const clean = !differs(st);
    if (ownWords() && !window.confirm(x ? t('bt.f.replace', { name: x.name }) : t('bt.f.replaceNone'))) return false;
    // (`given` — only what the template gave: a name or a picture of the owner's own is never taken for the template's by the next one)
    const mine = { name: !!f.name.trim() && f.name !== st.given.name, avatar: !!f.avatar && f.avatar !== st.given.avatar };
    if (!mine.name) f.name = x ? freeName(x.name, names()) : '';
    if (!mine.avatar) { f.avatar = x?.avatar ?? ''; Object.assign(st.av, { ...avUiOf(f.avatar), uploading: st.av.uploading }); }
    st.given = { name: mine.name ? '' : f.name, avatar: mine.avatar ? '' : f.avatar };
    f.role = x ? x.name : 'custom'; f.access.write = x ? x.writes : true;
    st.soul = x ? soulOf(x) : ''; st.tpl = { id: x?.id ?? '', jobOn: false, first: x?.first ?? '' };
    delete st.errs.name; delete st.errs.avatar; delete st.errs.soul;
    // (a form with nothing typed in it: what the template gives is what the form was begun from — no draft)
    if (clean) begun();
    return true;
  }
  const begun = () => { st.base = JSON.stringify(st.f); st.soulBase = st.soul; st.tplBase = JSON.stringify(st.tpl); };
  // (once for each press: another section and back makes the view anew over the same draft)
  untrack(() => { if (editing || template === undefined || st.press === press) return; st.press = press; take(template); });
  // the service's health was read after the form was made, and names the templates: the words of the ready role that nobody typed go
  $effect(() => { if (!templates || st.tplKnown) return; untrack(() => { st.tplKnown = true; const clean = !differs(st); if (st.soul === roleSoul('coordinator')) st.soul = ''; if (st.f.role === 'coordinator') st.f.role = 'custom'; if (clean) begun(); else st.soulBase = ''; }); });
  // the name the template gave is free in the workspace the bot is made for: another one chosen — looked for anew
  $effect(() => { const ws = f.workspace; const all = data.bots; if (!templates || !ws) return; untrack(() => { const x = templateOf(st.tpl.id); if (!x || st.busy || !st.given.name || st.f.name !== st.given.name) return; const name = freeName(x.name, all.filter(b => b.workspace === ws).map(b => b.name)); if (name === st.f.name) return; const clean = !differs(st); st.f.name = name; st.given.name = name; if (clean) begun(); }); });
  // a bot of before under this name: said at the name, half a second after the last letter (the service reads its home in the workspace)
  let left = $state('');
  $effect(() => {
    const on = templates; const ws = f.workspace; const name = f.name.trim(); left = ''; if (!on || !ws || !name) return;
    let gone = false; const at = setTimeout(() => { agents.botLeft(ws, name).then(r => { if (!gone && r?.left) left = name; }, () => {}); }, 500);
    return () => { gone = true; clearTimeout(at); };
  });
  $effect(() => { untrack(() => shown(key, st)); return () => untrack(() => release(key)); });
  // the record as it is now: what the edit was begun from, untouched fields with it (and so when the form is shown again)
  $effect(() => { const rec = editing && bot ? data.bot(bot.id) : null; if (!rec) return; const fields = fieldsOf(rec); untrack(() => rebase(st, fields, signInOf)); });
  // a new bot's workspace may have stopped since its draft began: checked once each time the page is shown (once what runs is known) — the
  // first that runs instead, said; one that stops while the page is shown is said by "Create a bot" (`submit`)
  let wsChecked = false;
  $effect(() => { const list = running; if (editing || wsChecked || !list.length) return; wsChecked = true; untrack(() => { const was = st.f.workspace; if (!was || list.some(p => p.name === was)) return; st.f.workspace = list[0].name; st.wsMoved = was; }); });
  const f = $derived(st.f);
  // the models offered are the ones the proxy of the bot's workspace lists today (`modelsFor`)
  $effect(() => { void data.loadGateCatalog(f.workspace); });
  const base = $derived(st.base);
  const dirty = $derived(differs(st));
  const errs = $derived(st.errs);
  const busy = $derived(st.busy);
  // ---- "What the bot may ask for": the switches of the bot's requests — a bot's form only, a service that names `bot_requests`, the
  // switches its record has. Fields of the form: in its draft and its mark of what is not saved, sent by "Save", a refusal at the switch
  const reqOn = $derived(editing && data.knows('bot_requests') === true && Object.keys(f.requests_allowed).length > 0);
  const reqShown = $derived(SWITCHES.filter(k => typeof f.requests_allowed[k] === 'boolean'));
  function flipReq(k: (typeof SWITCHES)[number]) { f.requests_allowed[k] = !f.requests_allowed[k]; delete errs.requests; st.reqBad = null; }
  // ---- "Bot engine": the engines of the workspace's catalog that carry a bot, their modes, the sign-ins that fit the
  // chosen one (the core's rule, which the service checks a save by)
  $effect(() => { if (f.workspace) void data.loadEngines(f.workspace); });
  const engList = $derived(data.engines[f.workspace] ?? []);
  const engines = $derived(botEngines(engList, f.agent, engineTitle));
  const eng = $derived(engList.find(e => e.id === f.agent) ?? null);
  const engName = $derived(eng?.title ?? engineTitle(f.agent));
  const modes = $derived(botModes(eng, f.agent));
  const fitting = (agent: string) => data.accounts.filter(a => accountFits(agent, a.provider));
  const fit = $derived(fitting(f.agent));
  /** The model saved for this engine stays offered; another engine's is no model here */
  const models = $derived(modelsFor(f.agent, f.workspace, f.agent === bot?.agent ? bot?.model : null, f.model));
  /** gate · an account · the pool — its own state: "account" with no account picked yet is still "account" */
  const signIn = $derived(st.signIn);
  const engineChanged = $derived(editing && f.agent !== (bot?.agent || 'claude'));
  function pickEngine(id: string) {
    f.agent = id; delete errs.engine; delete errs.mode;
    // a new bot's workers follow its chat's engine until the owner chooses them
    if (!editing && !st.enginesTouched) f.worker_engines = [id];
    const ms = botModes(engList.find(e => e.id === id), id);
    if (!ms.includes(f.mode)) f.mode = ms.includes('full') ? 'full' : ms[0];
    if (f.model && !modelsFor(id, f.workspace, id === bot?.agent ? bot?.model : null).includes(f.model)) f.model = '';
    // (…and so does a level it does not have, with a service that would drop it)
    if (f.effort && data.knows('engine_switch') === true && !adapterFor(id).effortsAll.includes(f.effort)) f.effort = '';
    // a sign-in the new engine does not read gives way to one it does, or to the pool
    if (signIn === 'account' && !fitting(id).some(a => a.id === f.account)) { const first = fitting(id)[0]; if (first) f.account = first.id; else { st.signIn = 'pool'; f.account = ''; } }
  }
  function pickSignIn(s: SignIn) {
    st.signIn = s; delete errs.engine;
    f.account = s === 'gate' ? GATE_ACCOUNT : s === 'pool' ? '' : fit.some(a => a.id === f.account) ? f.account : (fit[0]?.id ?? '');
  }
  // ---- the bot's new sign-in for its open conversations: what the last save of this form said of it (the edit's answer), then the bot's
  // record (`account_switch`, the frame `bots`) — the latest of the two; said while this form saved it or while it is not over. A service
  // from before (no `bot_account`): the new sign-in goes to a new conversation only — said when another one is picked, and after its save.
  // (Everything is read before the conditions: Svelte 5.57)
  const switchNow = $derived.by(() => { const said = st.switchSaid; const rec = editing && bot ? switchOf(data.bot(bot.id)?.account_switch) : null; void data.accounts; const s = latest(said, rec); return s && (!!said || switchOwed(s)) ? s : null; });
  // … and its new engine for the main chat, the same way: the edit's answer, then the record. Before the save — what it will do to that chat (a service
  // from before begins the main chat anew and closes the others: said as it was, `bots.f.newChat`)
  const engineNow = $derived.by(() => { const said = st.engineSaid; const rec = editing && bot ? engineSwitchOf(data.bot(bot.id)?.engine_switch) : null; const x = rec && rec.at >= (said?.at ?? 0) ? rec : said; return x && (!!said || switchOpen(x)) ? x : null; });
  const engineSays = $derived.by(() => { const part = botEngine.part, to = f.agent, chat = !!bot?.chat_session, old = keepsTalk(data.project(f.workspace)) === false, now = engineNow; return engineChanged ? part?.willWords(to, chat, old) ?? '' : now ? botEngine.said(now) : ''; });
  $effect(() => { if (engineChanged || engineNow) void botEngine.load().catch(() => {}); });
  const beforeSays = $derived.by(() => { const known = data.knows('bot_account'); const was = (JSON.parse(base) as Fields).account; const now = f.account; const saved = st.beforeSaved; return editing && known === false && (now !== was || saved); });
  let nameInput = $state<HTMLInputElement | null>(null);
  //  the voices there are — a service of before has none —, and where one may be tried: any chat of the bot's workspace while that runs
  $effect(() => { if (!talk.settings) agents.talkGet().then((v) => { talk.settings ??= v; }, () => { /* without it the form has no voices */ }); });
  const voices = $derived(talk.settings?.voices?.length ? talk.settings.voices : null);
  const voiceAt = $derived.by(() => { const p = data.running.find((x) => x.name === f.workspace && x.reachable !== false); const list = p?.sessions ?? []; const s = list.find((x) => x.id === bot?.chat_session) ?? list.find((x) => x.alive) ?? list[0]; return s ? { ws: f.workspace, session: s.id } : null; });
  const av = $derived(parseAvatar(f.avatar));
  /** What the field of the avatar shows besides the avatar (BotAvatarField.svelte): the set, the colour of the characters, what is
   *  chosen to stand behind and to wear — kept while characters change —, whether that is open, a picture on its way */
  const avUi = $derived(st.av);
  /** The service knows the budget of a bot's conversations (its health names it in the list `features`): the field is there,
   *  and goes. What the health says is taken once — at the opening of the form, or at the first read it sees when none came
   *  before — and held until the form closes: a read that fails meanwhile (the service restarting, a phone changing its
   *  network) does not take the field from under what the owner typed. Null — no health read yet that says either */
  const knows = (): boolean | null => { const h = data.health; const list = h?.features; return Array.isArray(list) ? list.includes('thread_budget') : h?.ok ? false : null; };
  // (the form's state keeps what was decided: the same fields go, whatever view shows it)
  const threadBudget = $derived(st.threadBudget);
  $effect(() => { const k = knows(); if (!st.decided && k !== null) untrack(() => { st.decided = true; st.threadBudget = k; }); });
  /** The level of items the workspace's agent keeps (`adapter` of the service's copy of a bot's items — this bot's, or another
   *  of the same workspace for a new one): below 3 it keeps no budget of a conversation, and the field says so. Null — not
   *  known (no copy says it): the hint as it was */
  const agentLevel = $derived.by(() => {
    const ws = f.workspace; const own = bot?.id ? data.botItems[bot.id]?.adapter ?? null : null; const copies = data.botItems; const all = data.bots;
    if (own != null) return own;
    for (const b of all) if (b.workspace === ws && copies[b.id]?.adapter != null) return copies[b.id]!.adapter;
    return null;
  });
  const oldAgent = $derived(agentLevel != null && agentLevel < 3);
  /** a service that took the budget of a conversation sent and did not keep it — one of before passes an unknown field by in
   *  silence: what the owner typed stays in the field, and why it was not kept stands at it. Only a limit can be lost: 0 is no
   *  limit, which is what a service that keeps none gives — a new bot's own default, and nothing to say */
  const notKept = (sent: BotBody, saved: Bot) => typeof sent.budget_thread_usd === 'number' && sent.budget_thread_usd > 0 && typeof saved.budget_thread_usd !== 'number';
  // ---- the engines of the workers
  /** The service knows the engines of the workers (its health names `worker_engines`): decided once, as `threadBudget` is — a
   *  service that does not names nothing new, and the form is as it was */
  const knowsEngines = (): boolean | null => { const h = data.health; const list = h?.features; return Array.isArray(list) ? list.includes('worker_engines') : h?.ok ? false : null; };
  const workerEngines = $derived(st.workerEngines);
  $effect(() => { const k = knowsEngines(); if (!st.enginesDecided && k !== null) untrack(() => { st.enginesDecided = true; st.workerEngines = k; }); });
  // (`st.enginesTouched`: the owner has chosen the engines of a new bot's workers — they no longer follow its chat's engine)
  /** Whether the workspace's adapter knows workers on other engines: its catalog carries `worker` (true); an adapter from
   *  before (false) — Claude Code only, no choice; the catalog not read (null) — the record's engines said, no choice */
  const knowsW = $derived(knowsWorkers(data.engines[f.workspace]));
  // ---- a worker on any installed engine: the switch "Any installed engine" over the engines of the workers
  /** The service knows the switch (its health names `worker_any`): decided once, as `workerEngines` is. Decided after the form was made
   *  (no health read yet then): a new bot gets its defaults — in what is typed where the owner has not changed it, and in what it was
   *  begun from, so that nothing reads as a draft */
  const workerAny = $derived(st.workerAny);
  $effect(() => { const k = named('worker_any'); if (!st.anyDecided && k !== null) untrack(() => { st.anyDecided = true; st.workerAny = k; if (k && !editing) {
    const was = JSON.parse(st.base) as Fields; if (st.f.worker_any === was.worker_any) st.f.worker_any = true; if (st.f.access.write === was.access.write) st.f.access.write = true; newBotAny(was); st.base = JSON.stringify(was);
  } }); });
  /** the engines installed in the workspace that a worker runs on, in the catalog's order: what "any installed" is now */
  const installed = $derived(installedWorkers(engList));
  /** the switch is the owner's here: the service knows it and the engines of the workers, the adapter knows the workers (`choosing`) */
  const anyShown = $derived(workerAny && workerEngines && knowsW === true);
  const anyOn = $derived(anyShown && f.worker_any);
  /** The engines the bot's workers run on: the switch on — every installed one, the engine a worker gets when the bot names none first
   *  (the service's order for the adapter, `settings_body`); off — the ticked ones. The lines of "ask / on their own" and a narrowing
   *  are of these */
  const wEngines = $derived.by(() => { const on = anyOn; const list = installed; const chosen = f.worker_engines; const agent = f.agent; return on ? anyEngines(list, chosen[0], agent) : chosen; });
  /** the engine a worker gets when the bot names none, the switch on: the record's `worker_engines[0]` */
  const anyFirst = $derived(wEngines[0] ?? f.agent);
  function flipAny() { f.worker_any = !f.worker_any; delete errs.workerEngines; }
  /** The engines offered: the catalog's that carry a worker and are installed, in its order; a chosen one it does not offer
   *  (not installed, no worker there, gone from the catalog) stays, with why — so that the owner can take it out */
  const workerOpts = $derived.by(() => {
    const list = engList; const chosen = f.worker_engines;
    const out = list.filter(e => e.installed && engineWorker(e)).map(e => ({ id: e.id, note: '' }));
    for (const id of chosen) if (!out.some(o => o.id === id)) { const e = list.find(x => x.id === id); out.push({ id, note: !e ? '' : !e.installed ? t('wk.f.notInstalled') : t('wk.f.noWorker') }); }
    return out;
  });
  /** What "ask / on their own" is on each chosen engine, for the bot as it is (its mode): the checks in words — full access
   *  without any checks said so —, and whether a worker starts there. By the catalog, or — not read (a stopped workspace, an
   *  agent that does not answer) — by the mirror of the adapter's table (botWorkers.ts `WORKER_MODES`, the mirror of
   *  `WORKER_MODES` in agentd/src/bots.rs: change them together): never the words of Claude Code for the other engines */
  const modeLines = $derived.by(() => {
    const list = engList; const choice = choiceOf(f.worker_mode); const mode = f.mode; const engines = wEngines;
    const read = knowsWorkers(list) === true;
    return engines.map(id => {
      // (an engine the record names that the workspace no longer has installed starts no worker whatever is chosen: said so,
      // and counted in the warning)
      const e = list.find(x => x.id === id); const missing = read && !!e && !e.installed;
      const w = workerOf(list, id); const row = w?.modes[choice] ?? null; const starts: Starts | 'missing' = missing ? 'missing' : startsOn(w, choice, mode);
      const what = missing ? t('wk.f.missing') : row ? t(`wk.checks.${row.checks}`) + (starts === 'dispatcher' ? t('wk.f.dispatcherNo') : '') : t('wk.f.noWorker');
      // its way in (agentd bots.rs `worker_opts`): on the chat's engine the bot's conversation's, else the workspace's — the
      // project's gate, the engine's own model
      const entry = id === f.agent ? 'chat' : 'workspace';
      return { id, checks: missing ? '' : row?.checks ?? '', starts, entry, text: t('wk.f.on', { engine: engineTitle(id), what }) };
    });
  });
  /** none of the chosen engines starts a worker for the bot as it is: a warning, not a refusal (the service does not judge it) */
  const noneStarts = $derived(modeLines.length > 0 && modeLines.every(l => l.starts !== 'ok'));
  /** the choice is the owner's here: the service knows the field and the adapter the workers */
  const choosing = $derived(workerEngines && knowsW === true);
  /** what "ask / on their own" is is said engine by engine: the service knows the engines of the workers, and the adapter is
   *  not one from before (whose workers run on Claude Code only — the words of Claude Code are true there) */
  const perEngine = $derived(workerEngines && knowsW !== false);
  function toggleEngine(id: string) {
    st.enginesTouched = true; delete errs.workerEngines;
    const on = f.worker_engines.includes(id);
    if (on && f.worker_engines.length > 1) f.worker_engines = f.worker_engines.filter(x => x !== id);
    else if (!on) f.worker_engines = [...f.worker_engines, id];
  }
  /** The chat's engine changed for a bot that is there: the workers on its engine before go by the workspace's way in from now
   *  on (`worker_opts`: the chat's way in is only for its own engine) — said, with a press that makes the new one the first
   *  (the executor's deviation 4) */
  const wasEngine = $derived(bot?.agent || 'claude');
  const movedOut = $derived(engineChanged && perEngine && wEngines.includes(wasEngine));
  const canFirst = $derived(engineChanged && choosing && wEngines[0] !== f.agent && (wEngines.includes(f.agent) || workerOpts.some(o => o.id === f.agent && !o.note)));
  /** the default: the first of the list; the others keep their order (an edit sends the list only when it changed) */
  function pickFirst(id: string) { st.enginesTouched = true; delete errs.workerEngines; f.worker_engines = [id, ...f.worker_engines.filter(x => x !== id)]; }
  // ---- a narrowing: the adapter stops, where they run, the bot's workers that the settings as they are written do not let a
  // worker be any more (agentd bots.rs `narrow` — at every write of the settings) — the form names them before the save, by the
  // same rule (botWorkers.ts `narrowingOf`, by the catalog or the mirror of the adapter's table), and saving them is a second
  // press
  /** the workers of the bot that run now and that saving the form as it is stops (or may stop: a mode set by hand that the
   *  catalog does not rank) — an adapter from before stops none; a service from before the engines of the workers draws
   *  nothing new (the form is as it was there) */
  const stops = $derived.by(() => {
    // (everything is read before the conditions: Svelte 5.57 keeps what a derived value's last run read) (a bot on
    // any installed engine whose catalog is not read: no engine of the six is taken from it)
    const list = engList; const old = knowsW === false || !workerEngines; const set = { mode: f.mode, choice: choiceOf(f.worker_mode), engines: choosing ? wEngines : workerAny && f.worker_any ? WORKER_ENGINES : enginesOf(bot) };
    const live = editing && bot ? data.botWorkers(bot).filter(w => w.bot?.kind === 'worker' && w.alive) : [];
    if (old) return [];
    return live.flatMap(w => { const why = narrowingOf(list, set, w); return why ? [{ w, why }] : []; });
  });
  const stopsSure = $derived(stops.filter(x => x.why !== 'maybe'));
  const stopsMay = $derived(stops.filter(x => x.why === 'maybe'));
  /** what saving stops, in words: each worker, its engine, why — and that pi and Oh My Pi lose their conversation */
  const stopWords = $derived.by(() => {
    const sure = stopsSure; const may = stopsMay;
    const title = (w: SessionInfo) => w.label || w.title;
    const item = (x: { w: SessionInfo; why: Narrowing }) => t('wk.stop.item', { title: title(x.w), engine: engineTitle(x.w.agent), why: t(`wk.stop.${x.why}`), lost: losesConversation(x.w.agent) ? t('wk.stop.lost') : '' });
    const mayItem = (x: { w: SessionInfo }) => t('wk.stop.mayItem', { title: title(x.w), engine: engineTitle(x.w.agent), mode: modeWord(x.w.permission_mode) ?? '?' });
    return [sure.length ? t('wk.stop.will', { list: sure.map(item).join(', ') }) : '', may.length ? t('wk.stop.may', { list: may.map(mayItem).join(', ') }) : ''].filter(Boolean).join(' ');
  });
  /** the first press of "Save" over a narrowing arms it: the button says what it does, the second saves. Its key — the
   *  workers and why: what changes after the first press is asked about anew */
  const stopKey = $derived(stops.map(x => `${x.w.id}:${x.why}`).join(' '));
  let armed = $state('');
  const armedNow = $derived(!!armed && armed === stopKey);
  const nameOk = $derived(f.name.trim().length > 0 && f.name.trim().length <= 40);
  const canSubmit = $derived(nameOk && !!av && (editing || !!f.workspace) && !busy && !avUi.uploading && (!editing || dirty));
  const modelLabel = (m: string) => (m ? m.replace(/^claude-/, '') : t('rt.modelDefault'));

  function pickRole(r: string) {
    f.role = r;
    if (editing) return;
    // the personality follows the role while it is the text of a role or empty; words of the owner's own are kept unless
    // the owner agrees to replace them
    const own = !!st.soul.trim() && !ROLES.some(x => roleSoul(x).trim() === st.soul.trim());
    if (!own) { st.soul = roleSoul(r); return; }
    if (r !== 'custom' && window.confirm(t('bots.f.replaceSoul'))) st.soul = roleSoul(r);
  }
  const num = (v: unknown, d: number) => { const n = Number(v); return Number.isFinite(n) ? n : d; };
  function body(): BotBody {
    const all: BotBody = { name: f.name.trim(), avatar: f.avatar, role: f.role, agent: f.agent, mode: f.mode, max_threads: Math.round(num(f.max_threads, MAX_THREADS.def)), max_workers: Math.round(num(f.max_workers, 2)), budget_task_usd: num(f.budget_task_usd, 1), budget_day_usd: num(f.budget_day_usd, 5), worker_mode: f.worker_mode, model: f.model, effort: f.effort, account: f.account, place: f.place.trim(), memory: { ...f.memory, diary_days: Math.max(1, Math.round(num(f.memory.diary_days, 90))), sleep_hour: Math.min(23, Math.max(0, Math.round(num(f.memory.sleep_hour, 3)))), sleep_idle_pct: Math.min(95, Math.max(50, Math.round(num(f.memory.sleep_idle_pct, 70)))), flush_pct: flushPct(f.memory.flush_pct) }, access: { ...f.access } };
    // the budget of a conversation goes only to a service that knows it: one of before passes an unknown field by in silence
    // (the number behind each budget that cannot be read is what the service reads a record without it as: 1, 5, no limit)
    if (threadBudget) all.budget_thread_usd = num(f.budget_thread_usd, 0);
    //  …and his voice only to one that has voices
    if (voices) all.voice = f.voice;
    // …and the engines of the workers, a whole list, only where the owner chose them: a service that knows them, an adapter
    // that knows the workers (an edit sends them when they changed)
    if (choosing) all.worker_engines = anyOn ? [anyFirst] : [...f.worker_engines];
    //  …with the switch of any installed engine, to a service that knows it: on, only the first of the engines goes — the one a worker
    // gets when the bot names none. The switch goes even where the engines do not (the catalog not read): a new bot keeps what the owner
    // chose of it
    if (workerAny) all.worker_any = f.worker_any;
    if (!editing) return { ...all, workspace: f.workspace, soul: st.soul, ...(templates && tpl ? { template: tpl.id, ...(tpl.job && jobs ? { jobs: [{ name: tpl.name, text: tpl.job.text, schedule: tpl.job.cron, enabled: st.tpl.jobOn }] } : {}) } : {}) };
    // (the switches of the bot's requests: only to a service that has them, and of them only the ones changed — below)
    if (reqOn) all.requests_allowed = { ...f.requests_allowed };
    // an edit sends only what changed: a bot renamed on another device keeps its new name when the avatar is changed here
    const was = JSON.parse(base) as Record<string, unknown>;
    const out = Object.fromEntries(Object.entries(all).filter(([k, v]) => JSON.stringify(v) !== JSON.stringify(was[k]))) as BotBody;
    // (with another engine the service drops the model and the level the edit does not name, or, on the way back, brings back the ones of before: named as they stand
    // in the form, empty ones too)
    if (out.agent !== undefined && data.knows('engine_switch') === true) { out.model = f.model; out.effort = f.effort; }
    // …and of the engines of the workers with the switch by what changed in the form: the switch when it was flipped; the engines
    // when they changed or the switch did (on, the record's order past its first is not sent back as one engine unasked)
    if (workerAny) {
      const anyMoved = f.worker_any !== was.worker_any; const listMoved = JSON.stringify(f.worker_engines) !== JSON.stringify(was.worker_engines);
      if (anyMoved) out.worker_any = f.worker_any; else delete out.worker_any;
      if (choosing && (anyMoved || listMoved)) out.worker_engines = all.worker_engines; else delete out.worker_engines;
    }
    // …and of `access` only the field changed: ticks or a switch made on the panel meanwhile stay as they are
    if (out.access) { const wa = was.access as Fields['access']; out.access = Object.fromEntries(Object.entries(f.access).filter(([k, v]) => wa[k as keyof Fields['access']] !== v)); }
    // …and of `memory` too: a switch flipped on the panel meanwhile is not sent back as it was when the form opened
    if (out.memory) { const wm = was.memory as Record<string, unknown>; out.memory = Object.fromEntries(Object.entries(all.memory!).filter(([k, v]) => JSON.stringify(v) !== JSON.stringify(wm[k]))) as Partial<BotMemoryOptions>; }
    // …and of the switches of the bot's requests: one turned on another device meanwhile is not sent back
    if (out.requests_allowed) { const wr = (was.requests_allowed ?? {}) as Record<string, unknown>; out.requests_allowed = Object.fromEntries(Object.entries(f.requests_allowed).filter(([k, v]) => wr[k] !== v)); }
    return out;
  }
  /** the fields of a limit of dollars: one left empty is no number — not 0, which means no limit */
  const MONEY: readonly Money[] = ['budget_task_usd', 'budget_thread_usd', 'budget_day_usd'];
  const blank = (v: unknown) => typeof v !== 'number' || !Number.isFinite(v);
  /** The field of the budget a refusal is about: it is marked invalid and described by the refusal's words, and typing in it
   *  puts them away (typing in another field of the line does not). The service names the field in its words (agents bots.rs
   *  `check`: Russian for "the budget of a task", "the budget of the chat", "the budget of a day"); null — the words name
   *  none, and any field of the line puts them away */
  const badBudget = $derived(st.badBudget);
  const budgetOf = (words: string): Money | null => (BUDGET_WORDS.find(([r]) => r.test(words))?.[1] as Money | undefined) ?? null;
  function typedIn(k: Money) { if (!badBudget || badBudget === k) { delete errs.budget; st.badBudget = null; } }
  /** the description of a field of the budget: the refusal's words when it is about it, else what the limits are */
  const describedBy = (k: Money) => (errs.budget && badBudget === k ? `${uid}-err-budget` : `${uid}-bud-h`);
  let formEl = $state<HTMLFormElement | null>(null);
  /** The field the last press of "Save" / "Create a bot" was refused about (by the form or by the service): its words stand over the
   *  buttons too — seen without scrolling —, and are said there; typing in the field puts them away with the field's own */
  const said = $derived(st.said);
  const saidWords = $derived(said ? errs[said] ?? '' : '');
  /** what of a field takes the focus when the save is refused about it */
  const FOCUS: Partial<Record<BotField, string>> = { workspace: 'select[name="workspace"]', name: 'input[name="name"]', avatar: '.faces .pick', role: 'select[name="role"], [name="role"][aria-checked="true"]', soul: 'textarea[name="soul"]', engine: 'select[name="agent"]', mode: 'input[name="mode"]:checked', threads: 'input[name="max_threads"]', workers: 'input[name="max_workers"]', workerEngines: 'input[name="worker_engine"]:not(:disabled)', advanced: 'select[name="effort"]', jobs: '[data-template-job-on]' };
  /** the focus to the field a refusal is about, the field in the middle of the view (not under the line of the buttons) */
  function focusField(k: BotField) {
    // (the engines of the workers refused while any installed one is chosen: no ticks to go to, the switch takes the focus)
    const sel = k === 'budget' ? `input[name="${badBudget ?? 'budget_task_usd'}"]` : k === 'requests' ? `[data-req="${st.reqBad ?? reqShown[0] ?? ''}"] .switch` : k === 'workerEngines' && anyOn ? '[data-worker-any] .switch' : FOCUS[k]; if (!sel) return;
    void Promise.resolve().then(() => { const el = formEl?.querySelector<HTMLElement>(sel); if (!el) return; el.scrollIntoView({ block: 'center' }); el.focus({ preventScroll: true }); });
  }
  // ---- the line of the buttons held at the bottom of the view: the form fills the view, the cards scroll over the line and nothing passes
  // under it, while there is room over it for a field with its label; a lower view — a phone on its side with its keyboard open — scrolls
  // the whole form, and the line is at its end. Measured on the form (as high as the view in both cases)
  let footEl = $state<HTMLElement | null>(null);
  let scrollEl = $state<HTMLElement | null>(null);
  let loose = $state(false);
  /** the room a field with its label needs over the line (measured: a label of 18 px, a gap, a field of 44 px under a finger, a margin) */
  const ROOM = 96;
  /** The field that has the focus stays in view with its label over it (`scroll-margin-top`) when the form grows lower or lets its line go:
   *  the keyboard of iOS makes the app as high as what is seen — nothing else brings the field back from under it —, and the mode "not
   *  held" scrolls another box than the cards did */
  function keepFocus() {
    const a = document.activeElement as HTMLElement | null; const form = formEl; const sc = loose ? form : scrollEl;
    if (!a || !form || !sc || !form.contains(a) || !a.matches('input, select, textarea') || footEl?.contains(a)) return;
    const r = a.getBoundingClientRect(); const s = sc.getBoundingClientRect();
    if (r.top - 24 < s.top - 0.5 || r.bottom > s.bottom + 0.5) a.scrollIntoView({ block: 'nearest' });
  }
  $effect(() => {
    const form = formEl; const foot = footEl; const inner = scrollEl; if (!form || !foot || !inner || typeof ResizeObserver !== 'function') return;
    let lastH = form.clientHeight;
    // (the mode changes: the place read so far goes to the box that scrolls now — the cards start at the top of both)
    const measure = () => {
      const was = loose; const at = was ? form.scrollTop : inner.scrollTop; const h = form.clientHeight; const lower = h < lastH; lastH = h;
      const now = h - foot.offsetHeight < ROOM;
      if (now !== was) { loose = now; void tick().then(() => { (now ? form : inner).scrollTop = at; keepFocus(); }); }
      else if (lower) keepFocus();
    };
    untrack(measure); const ro = new ResizeObserver(() => untrack(measure)); ro.observe(form); ro.observe(foot);
    return () => ro.disconnect();
  });
  // the plates of the roles: one stop of the Tab key (radioKeys.ts)
  let roleRove = $state<string | null>(null);
  /** the roles offered: the app's, and a role of own words (one written elsewhere) after them — the record's while the record has it, so that
   *  another role picked can be taken back, and the list does not turn into plates under the finger */
  const roles = $derived.by<string[]>(() => { const app = ROLES as readonly string[]; const was = (JSON.parse(base) as Fields).role; const now = f.role; return [...ROLES, ...[was, now].filter((r, i, all) => !!r && !app.includes(r) && all.indexOf(r) === i)]; });
  /** The plates take more than two rows in the width of the field: the same roles as a list. Measured on a copy of the plates laid out in that
   *  width where nobody sees it — the words of four languages and a role of forty characters of one's own, not their length */
  let gaugeEl = $state<HTMLElement | null>(null);
  let roleList = $state(false);
  $effect(() => {
    const g = gaugeEl; if (!g || typeof ResizeObserver !== 'function') return;
    const measure = () => { roleList = new Set([...g.children].map(b => Math.round(b.getBoundingClientRect().top))).size > 2; };
    measure(); const ro = new ResizeObserver(measure); ro.observe(g);
    return () => ro.disconnect();
  });
  async function submit(e?: Event) {
    e?.preventDefault();
    if (!nameOk) { errs.name = t('bots.f.needName'); st.said = 'name'; focusField('name'); return; }
    if (!av) { errs.avatar = t('bots.f.needAvatar'); st.said = 'avatar'; focusField('avatar'); return; }
    // a new bot's workspace stopped since it was chosen: said at the field, nothing goes
    if (!editing && !running.some(p => p.name === f.workspace)) { errs.workspace = t('bf.wsStopped', { ws: f.workspace }); st.said = 'workspace'; focusField('workspace'); return; }
    if (!canSubmit) return;
    // an empty limit of dollars: nothing goes, the field says why and has the focus
    const empty = MONEY.find(k => (k !== 'budget_thread_usd' || threadBudget) && blank(f[k]));
    if (empty) { errs.budget = t('bots.f.needNumber'); st.badBudget = empty; st.said = 'budget'; focusField('budget'); return; }
    // saving stops workers that run: the first press says so on the button and in the live region, the second saves
    if (stops.length && !armedNow) { armed = stopKey; return; }
    // (the answer is written into the form's state — `st` —, not into this view: a view made anew meanwhile shows it, and a view that
    // goes leaves it to the next one)
    const first = st.tpl.first;
    st.busy = true; st.errs = {}; st.badBudget = null; st.said = null; st.wsMoved = ''; st.reqBad = null;
    try {
      const sent = body();
      const saved = editing ? await agents.botUpdate(bot!.id, sent) : await agents.botCreate(sent);
      // (a new sign-in: what came of it for the open conversations; a service from before says nothing of them)
      if (editing && sent.account !== undefined) { const sw = switchOf((saved as { account_switch?: unknown }).account_switch); if (sw) st.switchSaid = sw; else if (data.knows('bot_account') === false) st.beforeSaved = true; }
      if (editing && sent.agent !== undefined) st.engineSaid = engineSwitchOf(saved.engine_switch);
      const lost = notKept(sent, saved);
      st.base = JSON.stringify(fieldsOf(saved)); st.f = fieldsOf(saved); st.signIn = signInOf(st.f.account); armed = '';
      if (lost && editing) { st.f.budget_thread_usd = sent.budget_thread_usd!; st.errs = { budget: t('wait.f.notKept') }; st.badBudget = 'budget_thread_usd'; st.said = 'budget'; }
      // a new bot is created: its draft goes at once (the page closes)
      if (!editing) { if (templates) keepFirst(saved.id, first); forgetBotDraft(NEW_BOT); }
      ondone(saved, !editing);
      if (lost && !editing) toast(t('wait.f.notKeptNew'), 'bad');
    } catch (err) {
      // 502: the record is saved, the workspace refused the bot's files — the bot is there, the owner is told why its files
      // are not
      if ((err as { status?: number }).status === 502) {
        await data.loadBots();
        const name = f.name.trim().toLowerCase();
        const saved = editing ? data.bot(bot!.id) : data.bots.find(b => b.workspace === f.workspace && b.name.toLowerCase() === name);
        if (saved) { toast(msg(err), 'bad'); st.base = JSON.stringify(fieldsOf(saved)); st.f = fieldsOf(saved); st.signIn = signInOf(st.f.account); if (!editing) { if (templates) keepFirst(saved.id, first); forgetBotDraft(NEW_BOT); } ondone(saved, !editing); return; }
      }
      // (the field of the budget a refusal names, before the one its words name)
      const field = errorField(err); const named = (err as { field?: unknown }).field; st.errs = { [field]: msg(err) }; st.badBudget = field === 'budget' ? ((MONEY as readonly unknown[]).includes(named) ? (named as Money) : budgetOf(msg(err))) : null;
      st.reqBad = field === 'requests' ? switchOfField(named) : null;
      st.said = field; focusField(field);
    } finally { st.busy = false; settle(key); }
  }
  // "Undo changes": the form is its record again — the field of the avatar opens as for it (its set, its colour, what it wears; a picture on
  // its way stays on its way, and its answer does not come back into the form: BotAvatarField.svelte), the words go, and so does the second
  // press a narrowing armed — the same change made again is asked about anew
  function revert() { st.f = JSON.parse(base) as Fields; st.errs = {}; st.badBudget = null; st.said = null; st.wsMoved = ''; st.reqBad = null; st.signIn = signInOf(st.f.account); Object.assign(st.av, { ...avUiOf(st.f.avatar), uploading: st.av.uploading }); armed = ''; }
</script>

<!-- the words of a refusal at its field; when the save was refused about it they stand over the buttons too, and are said there (the
     words about the form as a whole stand only there, `form`) -->
{#snippet err(k: BotField)}{#if errs[k]}<div class="ferr" role={said === k && k !== 'form' ? undefined : 'alert'} data-field={k} id="{uid}-err-{k}">{errs[k]}</div>{/if}{/snippet}

<!-- three cards — "Who it is" (who the bot is and what it knows of itself), "How it works" (what it may do and how much), "Engine and
     sign-in" (what it thinks with and who pays) —, every field of before in one of them; a label over each field; at the end of the cards
     when what comes into force when. Under them the line of the buttons, held at the bottom of the view that scrolls the form, the words
     of a save refused and of what saving stops over the buttons. The cards and the line are as wide as 880 px at most, in the middle of
     what scrolls (a panel beside the conversation — its width) -->
<form class="bot-form" class:editing class:loose onsubmit={submit} novalidate aria-busy={busy} bind:this={formEl} use:foldTop>
  <div class="fscroll" data-form-scroll bind:this={scrollEl}>
  <div class="cards">
    <section class="fcard" data-form-card="who" aria-labelledby="{uid}-c-who">
      <h3 id="{uid}-c-who">{t('bf.card.who')}</h3>
      <div class="frow" data-ws-field>
        <span class="lbl" id="{uid}-ws">{t('bots.f.workspace')}</span>
        {#if editing}<div class="inl"><span class="chip mono fixed">{f.workspace}</span><span class="hint">{t('bots.f.wsFixed')}</span></div>
        {:else if running.length}<select name="workspace" aria-labelledby="{uid}-ws" bind:value={f.workspace} disabled={busy}>{#each running as p (p.name)}<option value={p.name}>{p.name}</option>{/each}</select>
        {:else}<span class="hint warn">{t('bots.f.noWs')}</span>{/if}
        {#if !editing && st.wsMoved}<span class="hint warn" data-ws-moved>{t('bf.wsMoved', { was: st.wsMoved, ws: f.workspace })}</span>{/if}
        {@render err('workspace')}
      </div>
      <!-- "the workspace is stopped — wake on a message": the switch of the bot's workspace — the same one as over a stopped workspace's
           conversation and in its menu; a setting of the workspace, not of the form: it applies at once, and is in no draft (its hint says so) -->
      <!-- where the bot answers the owner besides the app — a setting of the channel, applied at once as well -->
      {#if editing && bot && data.knows('bot_messengers') === true}<div class="frow" data-form-messengers><span class="lbl">{t('msgr.card')}</span><BotMessengers {bot} /></div>{/if}
      {#if data.wakes() && f.workspace}
        <div class="frow"><span class="lbl">{t('wake.formLabel')}</span><div class="wake" data-form-wake><WakeSwitch ws={f.workspace} /><span class="hint">{t('wake.formHint', { ws: f.workspace })}</span></div></div>
      {/if}
      <!-- the role: the app's roles as plates in a row (a role of the record's own words after them); plates that do not fit in two rows — a
           list of the same roles; the personality follows it while it is a role's text (a new bot), the owner's own words are asked about first -->
      {#if templates}
        <!-- the template in the place of the role -->
        <div class="frow" data-template-field>
          <label class="lbl" for="{uid}-tpl">{t('bt.f.template')}</label>
          <div class="inl tplr">
            <select id="{uid}-tpl" name="template" value={st.tpl.id} disabled={busy} onchange={(e) => { const el = e.currentTarget as HTMLSelectElement; if (!take(el.value || null)) el.value = st.tpl.id; }}><option value="">{t('bt.f.none')}</option>{#each BOT_TEMPLATES as x (x.id)}<option value={x.id}>{x.name}</option>{/each}</select>
            {#if onbrowse}<button type="button" class="browse" data-templates-browse disabled={busy} onclick={onbrowse}>{t('bt.f.browse')}</button>{/if}
          </div>
          <span class="hint engine">{engName} · {modelLabel(f.model)}{f.effort ? ` · ${t('bots.f.effort')} ${f.effort}` : ''}</span>
          {@render err('role')}
        </div>
      {:else if editing && bot?.template}
        <div class="frow" data-template-of={bot.template}><span class="lbl">{t('bt.f.template')}</span><div class="inl"><span class="chip fixed">{templateOf(bot.template)?.name ?? bot.template}</span><span class="hint">{t('bt.f.from')}</span></div>
          <span class="hint engine">{engName} · {modelLabel(f.model)}{f.effort ? ` · ${t('bots.f.effort')} ${f.effort}` : ''}</span></div>
      {:else}
      <div class="frow" data-role-field>
        <span class="lbl" id="{uid}-role">{t('bots.f.role')}</span>
        {#if roleList}
          <select name="role" aria-labelledby="{uid}-role" value={f.role} title={roleLabel(f.role)} disabled={busy} data-role-list onchange={(e) => pickRole((e.currentTarget as HTMLSelectElement).value)}>{#each roles as r (r)}<option value={r}>{roleLabel(r)}</option>{/each}</select>
        {:else}
          <div class="roles" role="radiogroup" aria-labelledby="{uid}-role" tabindex="-1" onkeydown={radioKeys} onfocusout={(e) => { if (leftGroup(e)) roleRove = null; }}>
            {#each roles as r (r)}<button type="button" name="role" value={r} role="radio" aria-checked={f.role === r} class:active={f.role === r} tabindex={(roleRove ?? f.role) === r ? 0 : -1} data-role={r} disabled={busy} onfocus={() => (roleRove = r)} onclick={() => pickRole(r)}>{roleLabel(r)}</button>{/each}
          </div>
        {/if}
        <!-- (the plates measured where nobody sees them, in the width of the field: how many rows they take) -->
        <div class="roles-gauge" aria-hidden="true" inert><div class="roles" bind:this={gaugeEl}>{#each roles as r (r)}<button type="button" tabindex="-1" class:active={f.role === r}>{roleLabel(r)}</button>{/each}</div></div>
        <span class="hint engine">{engName} · {modelLabel(f.model)}{f.effort ? ` · ${t('bots.f.effort')} ${f.effort}` : ''}</span>
        {@render err('role')}
      </div>
      {/if}
      <div class="frow">
        <label class="lbl" for="{uid}-name">{t('bots.f.name')}</label>
        <input bind:this={nameInput} id="{uid}-name" name="name" type="text" maxlength="40" autocomplete="off" spellcheck="false" placeholder={t('bots.f.namePh')} bind:value={f.name} disabled={busy} aria-invalid={!!errs.name} aria-describedby={errs.name ? `${uid}-err-name` : undefined} oninput={() => delete errs.name} />
        {@render err('name')}
        <span class="live-slot" role="status" data-name-left>{#if left && left === f.name.trim()}<span class="hint warn">{t('bt.f.left')}</span>{/if}</span>
      </div>
      <div class="frow">
        <span class="lbl" id="{uid}-ava">{t('bots.f.avatar')}</span>
        <BotAvatarField {f} av={avUi} {errs} {busy} {uid} {said} labelId="{uid}-ava" />
      </div>
      <!-- the personality: a new bot's is written here; a bot's that is there — in "Memory", with the history of its texts -->
      {#if !editing}
        <div class="frow">
          <label class="lbl" for="{uid}-soul">{t('bots.f.soul')}</label>
          <textarea id="{uid}-soul" name="soul" rows={tpl ? 10 : 4} placeholder={t('bots.f.soulPh')} bind:value={st.soul} disabled={busy}></textarea>
          <span class="hint">{t(tpl ? 'bt.f.soulHint' : 'bf.soulHint')}</span>
          {@render err('soul')}
        </div>
      {:else}
        <button type="button" class="link soul-link" data-soul-link onclick={() => ui.showBotView('memory')}><Icon name="book" size="s" /> {t('bf.soulLink')}</button>
        {@render err('soul')}
      {/if}
    </section>

    <!-- what else the bot is made with — the template's job, and the first message -->
    {#if templates}
      <section class="fcard" data-form-card="with" aria-labelledby="{uid}-c-with">
        <h3 id="{uid}-c-with">{t('bt.f.with')}</h3>
        {#if tpl?.job && jobs}
          <div class="frow" data-template-job-row>
            <label class="wany-swl"><button type="button" class="switch" class:on={st.tpl.jobOn} role="switch" aria-checked={st.tpl.jobOn} aria-label={`${t('bt.f.jobOn')}: ${t(`bt.${tpl.id}.when`)}`} aria-describedby="{uid}-job-h" disabled={busy} data-template-job-on onclick={() => (st.tpl.jobOn = !st.tpl.jobOn)}></button><b>{t(`bt.${tpl.id}.when`)}</b></label>
            <span class="hint wany-h" id="{uid}-job-h">{t(`bt.${tpl.id}.job`)}. {t(st.tpl.jobOn ? 'bt.f.jobNow' : 'bt.f.jobOff')}.</span>
            <span class="hint wany-h jobtxt" lang="en">{tpl.job.text}</span>
            {@render err('jobs')}
          </div>
        {/if}
        <div class="frow">
          <label class="lbl" for="{uid}-first">{t('bt.f.first')}</label>
          <textarea id="{uid}-first" name="first" rows="3" maxlength="4000" placeholder={t('bt.f.firstPh')} bind:value={st.tpl.first} disabled={busy}></textarea>
          <span class="hint">{t('bt.f.firstHint')}</span>
        </div>
      </section>
    {/if}

    <section class="fcard" data-form-card="how" aria-labelledby="{uid}-c-how">
      <h3 id="{uid}-c-how">{t('bf.card.how')}</h3>
      <!-- the mode: a choice where the engine has both, else one line why not; its engine is chosen in "Engine and sign-in", and what a
           change of the engine does to it is said there too -->
      {#if modes.length > 1}
        <div class="frow modes" role="radiogroup" aria-labelledby="{uid}-mode" data-modes={modes.join(' ')}>
          <span class="lbl" id="{uid}-mode">{t('bots.f.mode')}</span>
          <label class="rad"><input type="radio" name="mode" value="dispatcher" bind:group={f.mode} disabled={busy} /><span><b>{t('bots.f.dispatcher')}</b><small>{t('bots.f.dispatcherHint')}</small></span></label>
          <label class="rad"><input type="radio" name="mode" value="full" bind:group={f.mode} disabled={busy} /><span><b>{t('bots.f.full')}</b><small>{t('bots.f.fullHint')}</small></span></label>
          {@render err('mode')}
        </div>
      {:else}
        <div class="frow"><span class="lbl">{t('bots.f.mode')}</span><p class="mode-one" data-mode-one={modes[0]}><b>{t(modes[0] === 'dispatcher' ? 'bots.f.dispatcher' : 'bots.f.full')}</b> — {t('bots.f.onlyHands')}</p>{@render err('mode')}</div>
      {/if}
      <!-- "at a time": how many of the bot's conversations — the common chat and the ones opened next to it — are in a turn at once; the
           service keeps it within 1–8 and says so in its own words next to the field -->
      <div class="frow" data-threads-field>
        <label class="lbl" for="{uid}-threads">{t('bots.f.threads')}</label>
        <div class="inl nums"><span class="grp"><span>{t('bots.f.threads1')}</span><input id="{uid}-threads" class="n" type="number" name="max_threads" min={MAX_THREADS.min} max={MAX_THREADS.max} step="1" aria-label={t('bots.f.threadsLabel')} aria-describedby="{uid}-threads-h" aria-invalid={!!errs.threads} bind:value={f.max_threads} disabled={busy} oninput={() => delete errs.threads} /><span>{t('bots.f.threads2')}</span></span></div>
        <span class="hint" id="{uid}-threads-h">{t('bots.f.threadsHint')}</span>
        {@render err('threads')}
      </div>

      <h4 id="{uid}-wk">{t('bf.sub.workers')}</h4>
      <div class="frow" data-workers-field>
        <div class="inl nums" role="group" aria-labelledby="{uid}-wk">
          <span class="grp"><span>{t('bots.f.atOnce1')}</span><input class="n" type="number" name="max_workers" min="1" max="8" step="1" aria-label={t('bots.f.atOnceLabel')} bind:value={f.max_workers} disabled={busy} /><span>{t('bots.f.atOnce2')}</span></span>
        </div>
        <!-- the engines of the workers: a choice from the catalog, the first the default; an adapter from before — Claude Code only; the catalog
             not read — the record's engines, the choice while the workspace runs -->
        {#if workerEngines}
          {#if choosing}
            <!-- the switch "Any installed engine" over the list (a service that knows it) — on, what it means and the engines it means now,
                 and which of them a worker gets when the bot names none (more than one installed); off, the list as it was -->
            {#if anyShown}
              <div class="wany" data-worker-any={f.worker_any ? 'on' : 'off'}>
                <label class="wany-swl"><button type="button" class="switch" class:on={f.worker_any} role="switch" aria-checked={f.worker_any} aria-label={t('wk.any.label')} aria-describedby="{uid}-wany-h" aria-invalid={(anyOn && !!errs.workerEngines) || undefined} disabled={busy} onclick={flipAny}></button><b>{t('wk.any.label')}</b></label>
                <span class="hint wany-h" id="{uid}-wany-h" data-worker-any-says>{f.worker_any ? t('wk.any.on', { list: installed.map(id => engineTitle(id)).join(', ') }) : t('wk.any.off')}</span>
              </div>
            {/if}
            {#if anyOn}
              {#if installed.length > 1}
                <div class="inl wfirst" data-worker-any-first>
                  <label class="muted" for="{uid}-wany-first">{t('wk.any.first')}</label>
                  <select id="{uid}-wany-first" name="worker_engine_any_first" value={anyFirst} disabled={busy} onchange={(e) => pickFirst((e.currentTarget as HTMLSelectElement).value)}>{#each installed as id (id)}<option value={id}>{engineTitle(id)}</option>{/each}</select>
                </div>
              {/if}
            {:else}
              <div class="inl weng" role="group" aria-label={t('wk.f.enginesLabel')} data-worker-engines>
                <span class="muted">{t('wk.f.engines')}</span>
                {#each workerOpts as o (o.id)}
                  {@const on = f.worker_engines.includes(o.id)}
                  {@const last = on && f.worker_engines.length === 1}
                  <!-- (described by the service's refusal while there is one, and the last one by why it cannot be taken out) -->
                  <label class="rad inline chk" data-worker-engine={o.id}><input type="checkbox" name="worker_engine" value={o.id} checked={on} aria-invalid={!!errs.workerEngines || undefined} aria-describedby={[errs.workerEngines ? `${uid}-err-workerEngines` : '', last ? `${uid}-wlast` : ''].filter(Boolean).join(' ') || undefined} disabled={busy || last} onchange={() => toggleEngine(o.id)} /> {engineTitle(o.id)}{#if o.note}{' '}<small class="enote">({o.note})</small>{/if}</label>
                {/each}
              </div>
              {#if f.worker_engines.length === 1}<span class="hint" id="{uid}-wlast" data-workers-last>{t('wk.f.last')}</span>{/if}
              {#if f.worker_engines.length > 1}
                <div class="inl wfirst" data-worker-first>
                  <label class="muted" for="{uid}-wfirst">{t('wk.f.first')}</label>
                  <select id="{uid}-wfirst" name="worker_engine_first" value={f.worker_engines[0]} aria-describedby="{uid}-wfirst-h" disabled={busy} onchange={(e) => pickFirst((e.currentTarget as HTMLSelectElement).value)}>{#each f.worker_engines as id (id)}<option value={id}>{engineTitle(id)}</option>{/each}</select>
                  <span class="hint" id="{uid}-wfirst-h">{t('wk.f.firstHint')}</span>
                </div>
              {/if}
            {/if}
          {:else if knowsW === false}
            <span class="hint" data-workers-old>{t('wk.f.old')}</span>
          {:else}
            <!-- (a bot on any installed engine whose catalog is not read: the record's list is only an order — said by the switch's name) -->
            <span class="hint" data-workers-unread>{workerAny && f.worker_any ? t('wk.any.label') : t('wk.f.now', { list: f.worker_engines.map(id => engineTitle(id)).join(', ') })} · {t('wk.f.unread')}</span>
          {/if}
        {/if}
        <!-- (a screen reader hears what each choice is, engine by engine, with the choice: the lines under it describe it) -->
        <div class="inl wm" role="radiogroup" aria-label={t('bots.f.workerMode')} aria-describedby="{uid}-wmh">
          <span class="muted">{t('bots.f.workerMode')}</span>
          <!-- (no hover of their own: what each choice is, is said under them, engine by engine) -->
          <label class="rad inline"><input type="radio" name="worker_mode" value="ask" bind:group={f.worker_mode} disabled={busy} /> {t('bots.f.ask')}</label>
          <label class="rad inline"><input type="radio" name="worker_mode" value="auto" bind:group={f.worker_mode} disabled={busy} /> {t('bots.f.auto')}</label>
        </div>
        {#if perEngine}
          <!-- what the owner's choice is on each chosen engine, by the catalog or the mirror of the adapter's table: full access without any
               checks said so (a live region: an engine ticked, a choice made — its line is said) -->
          <span class="hint wmh" id="{uid}-wmh" aria-live="polite" data-worker-modes>{#each modeLines as l (l.id)}<span data-worker-mode-of={l.id} data-checks={l.checks} data-starts={l.starts}><span data-worker-mode-text>{l.text}</span><span class="went" data-worker-entry={l.entry}>{' · '}{t(l.entry === 'chat' ? 'wk.entry.chat' : 'wk.f.entryWs')}</span></span>{/each}</span>
          {#if movedOut || canFirst}
            <!-- the chat's engine changed: the workers on the engine before go by the workspace's way in -->
            <div class="inl wmoved" data-workers-moved>{#if movedOut}<span class="hint warn">{t('wk.f.moved', { engine: engineTitle(wasEngine) })}</span>{/if}{#if canFirst}<button type="button" class="xs" data-worker-make-first disabled={busy} onclick={() => pickFirst(f.agent)}>{t('wk.f.makeFirst', { engine: engineTitle(f.agent) })}</button>{/if}</div>
          {/if}
          <!-- (a live region that is always there while the engines are chosen: its words come and go, so that a screen reader says them) -->
          <span class="live-slot" role="status" data-workers-live>{#if noneStarts}<span class="wwarn" data-workers-none>{t('wk.f.none')}</span>{/if}</span>
        {:else}
          <span class="hint" id="{uid}-wmh">{f.worker_mode === 'ask' ? t('bots.f.askHint') : t('bots.f.autoHint')}</span>
        {/if}
        {@render err('workers')}{@render err('workerEngines')}
      </div>

      <h4 id="{uid}-lim">{t('bf.sub.limits')}</h4>
      <!-- the budget in a row of two or three while the width allows it: "[1] $ per worker" · "[2] $ per chat" · "[5] $ per day"; the
           conversation's only when the service knows it. The first is the limit of one worker (`budget_task_usd`), not of a task of the bot's;
           what each of the three is says one hint under the row -->
      <div class="frow" data-budget-field>
        <span class="lbl" id="{uid}-bud">{t('bots.f.budget')}</span>
        <div class="trio nums" role="group" aria-labelledby="{uid}-bud">
          <span class="grp"><input class="n" type="number" name="budget_task_usd" min="0" max="1000" step="0.5" aria-label={t('bots.f.perWorker')} aria-describedby={describedBy('budget_task_usd')} aria-invalid={(!!errs.budget && badBudget === 'budget_task_usd') || undefined} bind:value={f.budget_task_usd} disabled={busy} oninput={() => typedIn('budget_task_usd')} /><span>{t('bots.f.perWorker')}</span><span class="dim">·</span></span>
          {#if threadBudget}<span class="grp"><input class="n" type="number" name="budget_thread_usd" min="0" max="1000" step="0.5" aria-label={t('wait.f.perThread')} aria-describedby={describedBy('budget_thread_usd')} aria-invalid={(!!errs.budget && badBudget === 'budget_thread_usd') || undefined} bind:value={f.budget_thread_usd} disabled={busy} oninput={() => typedIn('budget_thread_usd')} /><span>{t('wait.f.perThread')}</span><span class="dim">·</span></span>{/if}
          <span class="grp"><input class="n" type="number" name="budget_day_usd" min="0" max="1000" step="1" aria-label={t('bots.f.perDay')} aria-describedby={describedBy('budget_day_usd')} aria-invalid={(!!errs.budget && badBudget === 'budget_day_usd') || undefined} bind:value={f.budget_day_usd} disabled={busy} oninput={() => typedIn('budget_day_usd')} /><span>{t('bots.f.perDay')}</span></span>
        </div>
        <span class="hint bud-h" id="{uid}-bud-h" data-budget-hint><span>{t('bots.f.budgetWorker')}</span>{' '}{#if threadBudget}<span data-thread-budget-hint>{t('wait.f.threadHint')}</span>{' '}{#if oldAgent}<span class="old" data-thread-budget-old>{t('wait.f.oldAgent', { ws: f.workspace })}</span>{' '}{/if}{/if}<span>{t('bots.f.budgetDay')}</span>{' '}<span>{t('bots.f.noLimit')}</span></span>
        {@render err('budget')}
      </div>

      <!-- "What the bot may ask for" — a switch each, with what it lets the bot do and its limits in words; the service's refusal at the switch it
           names (at the group when it names none); when a change takes effect, under them -->
      {#if reqOn}
        <h4 id="{uid}-req">{t('rq.f.title')}</h4>
        <div class="frow rq-group" role="group" aria-labelledby="{uid}-req" data-req-switches={reqShown.join(' ')}>
          {#each reqShown as k (k)}
            {@const bad = !!errs.requests && st.reqBad === k}
            <div class="rq-opt" data-req={k} data-on={f.requests_allowed[k] ? '' : undefined}>
              <label class="rq-swl"><button type="button" class="switch" class:on={f.requests_allowed[k]} role="switch" aria-checked={!!f.requests_allowed[k]} aria-label={t(`rq.f.${k}`)} aria-describedby="{uid}-rq-{k}" aria-invalid={bad || undefined} disabled={busy} onclick={() => flipReq(k)}></button><b>{t(`rq.f.${k}`)}</b></label>
              <span class="hint rq-hint" id="{uid}-rq-{k}">{t(`rq.f.${k}Hint`)}</span>
              {#if bad}<div class="ferr rq-err" role={said === 'requests' ? undefined : 'alert'} data-field="requests" data-req-err={k}>{errs.requests}</div>{/if}
            </div>
          {/each}
          <span class="hint" data-req-when>{t('rq.f.when')}</span>
          {#if errs.requests && !st.reqBad}{@render err('requests')}{/if}
        </div>
      {/if}

      <!-- "Memory and sleep" and "Workspace conversations": their own headings -->
      <BotOptions bind:value={f.memory} bind:access={f.access} mode={f.mode} creating={!editing} {busy} workspace={f.workspace} savedModel={bot?.memory?.sleep_model ?? ''} />
    </section>

    <!-- "Engine and sign-in": the engine, its model and effort, the sign-in — the project's gate, an account that carries the engine, the pool
         —, the directory. A change of the engine that changes the mode is said here, where the owner looks. Foreign words (an engine's title,
         an account's label) wrap; a select stays inside the card -->
    <section class="fcard eng" data-form-card="engine" aria-labelledby="{uid}-c-eng">
      <h3 id="{uid}-c-eng">{t('bf.card.engine')}</h3>
      <div class="frow" role="group" aria-labelledby="{uid}-c-eng" data-engine-block>
        <div class="trio">
          <div class="cell"><label class="lbl" for="{uid}-agent">{t('bots.f.engine')}</label><select id="{uid}-agent" name="agent" value={f.agent} disabled={busy} onchange={(e) => pickEngine((e.currentTarget as HTMLSelectElement).value)}>{#each engines as e (e.id)}<option value={e.id}>{e.title}</option>{/each}</select></div>
          <div class="cell"><label class="lbl" for="{uid}-model">{t('bots.f.model')}</label><select id="{uid}-model" name="model" bind:value={f.model} disabled={busy}><option value="">{t('rt.modelDefault')}</option>{#each models as m (m)}<option value={m}>{m}</option>{/each}</select></div>
          <div class="cell"><label class="lbl" for="{uid}-effort">{t('bots.f.effort')}</label><select id="{uid}-effort" name="effort" bind:value={f.effort} disabled={busy}>{#each EFFORTS as e (e)}<option value={e}>{e || t('rt.modelDefault')}</option>{/each}</select></div>
        </div>
        {#if modes.length === 1}<span class="hint" data-engine-mode={modes[0]}>{t('bots.f.mode')}: <b>{t(modes[0] === 'dispatcher' ? 'bots.f.dispatcher' : 'bots.f.full')}</b> — {t('bots.f.onlyHands')}</span>{/if}
        {#if engineChanged && data.knows('engine_switch') !== true}<span class="hint warn" role="status" data-new-chat>{t('bots.f.newChat')}</span>{:else if engineSays}<span class="hint" class:warn={!engineChanged && engineNow?.state === 'refused'} role="status" data-engine-said={engineChanged ? 'will' : engineNow?.state}>{engineSays}</span>{/if}
        {@render err('engine')}
      </div>
      {#if voices}
        <div class="frow" data-bot-voice>
          <span class="lbl" id="{uid}-voice">{t('tl.voice')}</span>
          <VoicePick voice={f.voice} {voices} at={voiceAt} say={t(f.name.trim() ? 'tl.voice.say' : 'tl.voice.sayChat', { who: f.name.trim() })} {busy} labelledby="{uid}-voice" onpick={(v) => (f.voice = v)} />
        </div>
      {/if}
      <div class="frow">
        <div class="inl" role="radiogroup" aria-labelledby="{uid}-sign" data-signin={signIn}>
          <span class="lbl" id="{uid}-sign">{t('bots.f.signIn')}</span>
          <label class="rad inline"><input type="radio" name="signin" value="gate" checked={signIn === 'gate'} disabled={busy} onchange={() => pickSignIn('gate')} /> {t('bots.f.signGate')}</label>
          <label class="rad inline"><input type="radio" name="signin" value="account" checked={signIn === 'account'} disabled={busy || !fit.length} onchange={() => pickSignIn('account')} /> {t('bots.f.signAccount')}</label>
          {#if signIn === 'account'}<select name="account" aria-label={t('bots.f.signAccount')} bind:value={f.account} disabled={busy}>{#if !f.account}<option value="" disabled>{t('bots.f.pickAccount')}</option>{/if}{#each fit as a (a.id)}<option value={a.id}>{a.label}</option>{/each}{#if f.account && !fit.some(a => a.id === f.account)}<option value={f.account}>{f.account}</option>{/if}</select>{/if}
          <label class="rad inline"><input type="radio" name="signin" value="pool" checked={signIn === 'pool'} disabled={busy} onchange={() => pickSignIn('pool')} /> {t('bots.f.signPool')}</label>
        </div>
        <span class="hint" data-signin-hint>{signIn === 'gate' ? t('bots.f.signGateHint') : signIn === 'account' ? t('bots.f.signAccountHint') : t('bots.f.signPoolHint')}{#if !fit.length}{' · '}{t('bots.f.noAccounts', { engine: engName })}{/if}</span>
        {#if beforeSays}<span class="hint before" data-signin-before>{t('sw.before')}</span>{/if}
        <!-- what came of the new sign-in for the open conversations: a live region that is always there — the record's words come later -->
        <div class="live-slot sw-said" role="status" data-switch data-switch-said={switchNow ? (switchNow.waits ?? (switchOwed(switchNow) ? 'owed' : 'done')) : undefined}>{#if switchNow}<span class="sw-t">{switchTitle(switchNow)}</span><span class="sw-w" data-switch-words>{switchWords(switchNow)}</span>{#if switchNow.failedChats}<ul class="sw-f" data-switch-failed aria-label={t('sw.f.list')}>{#each switchNow.failedChats as u (u.chat)}<li data-switch-failed-chat={u.chat} data-switch-failed-why={u.why ?? ''}><span class="sw-fn">{unswitchedName(u)}</span>{#if unswitchedWhy(u)}{' — '}<span data-switch-failed-words>{unswitchedWhy(u)}</span>{/if}{#if u.error}<span class="sw-fe" data-switch-failed-error>{u.error}</span>{/if}</li>{/each}</ul>{:else if switchNow.failed && switchNow.note}<span class="sw-n" data-switch-note>{t('sw.service', { note: switchNow.note })}</span>{/if}{/if}</div>
      </div>
      <div class="frow">
        <label class="lbl" for="{uid}-place">{t('bots.f.place')}</label>
        <input id="{uid}-place" class="mono" name="place" type="text" autocomplete="off" spellcheck="false" placeholder="apps/site" bind:value={f.place} disabled={busy} />
        <span class="hint">{t('bots.f.placeHint')}</span>
        {@render err('advanced')}
      </div>
    </section>
    <!-- what comes into force when — one line at the end of the form, in the app's words (a service that moves the open conversations to a new
         sign-in — the sign-in is not of a new chat alone any more) -->
    {#if editing}<p class="hint later" data-later-hint>{t(data.knows('bot_account') === true ? 'sw.laterHint' : 'bots.f.laterHint')}</p>{/if}
  </div>
  </div>

  <!-- the line of the buttons (`data-form-foot`): held at the bottom of the view; over the buttons the words of a save refused and which of the
       workers that run saving stops — after the first press that one more saves (a live region that is always there while the bot is edited) -->
  <div class="foot" data-form-foot bind:this={footEl}>
    <div class="foot-in">
      {#if said === 'form'}{@render err('form')}
      {:else if saidWords}<p class="said" role="alert" data-form-said={said}><Icon name="alert" size="s" /><span>{saidWords}</span></p>{/if}
      {#if editing}<div class="live-slot" role="status" data-workers-stop>{#if stopWords}<p class="wstop" data-workers-stop-words>{stopWords}{#if armedNow}{' '}<span data-workers-stop-again>{t('wk.stop.again')}</span>{/if}</p>{/if}</div>{/if}
      <div class="acts">
        {#if editing}<button type="button" class="ghost revert" disabled={busy || !dirty} onclick={revert}>{t('bots.f.revert')}</button>
        {:else if oncancel}<button type="button" class="cancel" disabled={busy} onclick={oncancel}>{t('bots.f.cancel')}</button>{/if}
        <button type="submit" class="primary submit" disabled={!canSubmit} data-stops={armedNow ? stops.length : undefined}>{busy ? t('bots.f.saving') : armedNow ? (stopsSure.length ? t('wk.stop.save', { n: stopsSure.length }) : t('wk.stop.saveMay')) : editing ? t('common.save') : t('bots.f.create')}</button>
      </div>
    </div>
  </div>
</form>

<style>
  /* the form fills its view (which does not scroll): the cards scroll over the line of the buttons; `--form-bg` — the colour under
     the line (the main area's, a panel's) */
  .bot-form { flex: 1 1 auto; min-height: 0; display: flex; flex-direction: column; min-width: 0; font-size: 13px; text-align: start; }
  .fscroll { flex: 1 1 auto; min-height: 0; overflow: auto; overscroll-behavior: contain; display: flex; flex-direction: column; }
  /* a view too low for a field over the line: the whole form scrolls, the line at its end */
  .bot-form.loose { overflow: auto; overscroll-behavior: contain; }
  .bot-form.loose .fscroll { flex: none; min-height: auto; overflow: visible; }
  .cards { width: 100%; max-width: 912px; margin: 0 auto; padding: 12px 16px 16px; display: flex; flex-direction: column; gap: 16px; min-width: 0; }
  /* a card (not the app's `.card` — the canvas's —, nor its `.row` and `.two`) */
  .fcard { display: flex; flex-direction: column; gap: 14px; min-width: 0; padding: 12px 14px 16px; border: 1px solid var(--line-2); border-radius: var(--r-3); background: var(--bg-2); }
  .fcard > h3 { margin: 0; font-size: 14px; font-weight: 650; color: var(--fg-1); }
  .fcard > h4 { margin: 6px 0 -4px; padding-top: 10px; border-top: 1px solid var(--line-1); font-size: 11.5px; font-weight: 600; letter-spacing: .06em; text-transform: uppercase; color: var(--fg-3); }
  .frow { display: flex; flex-direction: column; align-items: stretch; gap: 6px; min-width: 0; }
  /* a field that takes the focus is brought into view with its label over it */
  .bot-form :is(input, select, textarea, button) { scroll-margin-top: 24px; }
  .lbl { font-size: 12.5px; font-weight: 600; color: var(--fg-2); overflow-wrap: anywhere; }
  .lbl::first-letter { text-transform: uppercase; }
  .frow > select, .frow > input[type="text"], .cell > select { width: 100%; max-width: 100%; min-width: 0; }
  .frow > textarea { width: 100%; min-height: 84px; font-size: 12.5px; line-height: 1.45; }
  .fixed { overflow-wrap: anywhere; }
  .wake { display: flex; flex-direction: column; gap: 6px; min-width: 0; }
  .inl { display: flex; align-items: center; gap: 6px 8px; flex-wrap: wrap; min-width: 0; }
  .inl select { width: auto; min-width: min(150px, 100%); max-width: 100%; }
  .hint { font-size: 11.5px; color: var(--fg-3); line-height: 1.4; overflow-wrap: anywhere; }
  .hint.warn { color: var(--warn); }
  .hint.engine { font-size: 12px; }
  .hint.later { margin: 0; padding: 0 2px; }
  .hint b { font-weight: 600; color: var(--fg-2); }
  /* the roles: the app's plates of one choice (`.seg` of app.css), wrapping, the chosen one in the accent */
  .roles { display: flex; flex-wrap: wrap; gap: 6px; align-self: flex-start; max-width: 100%; outline: none; background: transparent; padding: 0; border: 0; }
  .roles button { height: auto; min-height: 30px; padding: 3px 12px; border-radius: 999px; border: 1px solid var(--line-2); background: transparent; color: var(--fg-2); font-size: 12.5px; white-space: normal; text-align: center; overflow-wrap: anywhere; max-width: 100%; }
  .roles button.active { background: var(--accent-soft); border-color: transparent; color: var(--accent); font-weight: 600; }
  /* the copy that measures the plates: the width of the field, out of sight and of the flow (`inert`: no focus, nothing for a screen reader) */
  .frow[data-role-field] { position: relative; }
  .roles-gauge { position: absolute; top: 0; left: 0; right: 0; height: 0; overflow: hidden; visibility: hidden; pointer-events: none; }
  /* (a target of 24 px with a mouse too; 44 under a finger — the rule of the presses, below) */
  .soul-link { align-self: flex-start; display: inline-flex; align-items: center; gap: 6px; min-height: 24px; padding: 2px 0; border: 0; background: transparent; color: var(--accent); font-size: 12.5px; }
  .soul-link:hover { text-decoration: underline; }
  /* a service from before moves no open conversation; what came of a new sign-in — a box of its own under "Sign-in" */
  .hint.before { color: var(--warn-text, var(--warn)); }
  .sw-said { display: flex; flex-direction: column; gap: 2px; padding: 6px 9px; border-radius: var(--r-1); background: var(--bg-3); color: var(--fg-2); font-size: 12px; line-height: 1.45; overflow-wrap: anywhere; }
  .sw-said:empty { display: none; }
  .sw-said .sw-t { color: var(--fg-1); font-weight: 600; }
  .sw-said .sw-n { color: var(--fg-3); }
  /* the conversations not moved, one by one: the name and why in a line, the service's words under them */
  .sw-said .sw-f { margin: 2px 0 0; padding: 0 0 0 16px; display: flex; flex-direction: column; gap: 3px; }
  .sw-said .sw-fn { color: var(--fg-1); }
  .sw-said .sw-fe { display: block; color: var(--fg-3); font-size: 11.5px; }
  .ferr { font-size: 12px; color: var(--bad); line-height: 1.4; overflow-wrap: anywhere; min-width: 0; }
  .rad { display: flex; align-items: flex-start; gap: 9px; cursor: pointer; padding: 2px 0; }
  .rad input { margin-top: 3px; flex: none; }
  .rad > span { display: flex; flex-direction: column; gap: 1px; min-width: 0; }
  .rad b { font-weight: 500; color: var(--fg-1); }
  .rad small { color: var(--fg-3); font-size: 11.5px; line-height: 1.4; }
  .rad.inline { align-items: center; padding: 0; }
  .rad.inline input { margin-top: 0; }
  .mode-one { margin: 0; line-height: 1.45; color: var(--fg-2); overflow-wrap: anywhere; min-width: 0; }
  .mode-one b { font-weight: 500; color: var(--fg-1); }
  /* short numbers in a row of two or three while the width allows it; a select of the engine card the same */
  .trio { display: grid; gap: 8px 12px; grid-template-columns: repeat(auto-fit, minmax(min(100%, 180px), 1fr)); align-items: start; min-width: 0; }
  .cell { display: flex; flex-direction: column; gap: 6px; min-width: 0; }
  .nums { column-gap: 10px; }
  .nums .grp { display: inline-flex; align-items: center; gap: 6px; white-space: nowrap; min-width: 0; }
  .nums .grp > span { white-space: normal; overflow-wrap: anywhere; }
  .nums .grp > .dim { color: var(--fg-3); }
  .nums input.n { width: 56px; flex: none; text-align: center; padding: 0 6px; }
  /* what each limit of the budget is: a line each, under the row */
  .bud-h { display: flex; flex-direction: column; gap: 1px; }
  /* the workspace's agent keeps no budget of a conversation yet */
  .bud-h .old { color: var(--warn-text, var(--warn)); }
  .wm { margin-top: 2px; }
  /* the switches of the bot's requests — the switch and its name in a line, what it lets the bot do under them (as "Memory and sleep" has them) */
  .rq-group { gap: 10px; }
  .rq-opt { display: flex; flex-direction: column; gap: 3px; min-width: 0; }
  .rq-swl { display: inline-flex; align-items: center; gap: 9px; cursor: pointer; min-width: 0; }
  .rq-swl b { font-weight: 500; color: var(--fg-1); overflow-wrap: anywhere; min-width: 0; }
  .rq-hint, .rq-err { padding-left: 45px; }
  @media (pointer: coarse) { .rq-swl { min-height: 44px; } .rq-hint, .rq-err { padding-left: 52px; } }
  /* the engines of the workers: a choice each, wrapping whole; what the owner's choice is on each, a line each */
  /* the switch "Any installed engine" and its name in a line, what it means under them (as the switches of the requests) */
  .wany { display: flex; flex-direction: column; gap: 3px; min-width: 0; }
  .wany-swl { display: inline-flex; align-items: center; gap: 9px; cursor: pointer; min-width: 0; }
  .wany-swl b { font-weight: 500; color: var(--fg-1); overflow-wrap: anywhere; min-width: 0; }
  .wany-h { padding-left: 45px; }
  /* the text of the template's job, as the bot gets it */
  .jobtxt { color: var(--fg-2); }
  .tplr > select { flex: 1 1 200px; width: auto; min-width: 0; }
  .tplr > .browse { flex: none; white-space: normal; height: auto; min-height: 32px; }
  @media (pointer: coarse) { .wany-h { padding-left: 52px; } }
  .weng { column-gap: 12px; }
  .weng .chk { white-space: nowrap; }
  .enote { color: var(--fg-3); font-size: 11.5px; }
  .wfirst select { width: auto; min-width: 0; max-width: 100%; }
  .wmh { display: flex; flex-direction: column; gap: 1px; }
  /* what the form must say plainly — full access without any checks — and what will not start: the colour of a warning, not of a hint */
  .wmh [data-starts="cannot"], .wmh [data-starts="dispatcher"], .wmh [data-starts="missing"], .wmh [data-checks="none"] { color: var(--warn-text, var(--warn)); }
  /* a line's way in: quieter than what the choice is there */
  .wmh .went { color: var(--fg-3); }
  .wmoved { column-gap: 10px; }
  .wmoved .hint.warn { color: var(--warn-text, var(--warn)); }
  .wwarn { font-size: 12px; line-height: 1.4; color: var(--warn-text, var(--warn)); overflow-wrap: anywhere; }
  /* ---- the line of the buttons: at the bottom of what scrolls the form, its contents as wide as the cards and in their middle; the words of
     a save refused and of the workers that saving stops over the buttons; two buttons with long words wrap. A view too low for a field over
     it (a phone on its side with its keyboard) — at the end of the form */
  .foot { flex: none; background: var(--form-bg, var(--bg-1)); border-top: 1px solid var(--line-1); }
  /* (its fields keep their height there: since the top bar of a low screen is 44 px — a field of 44 px and its label fit in what the keyboard
     leaves — 90 px of a phone of 667×375 with the keyboard of Chrome, 75 with the one of iOS) */
  .foot-in { max-width: 912px; margin: 0 auto; padding: 8px 16px; display: flex; flex-direction: column; gap: 6px; min-width: 0; }
  .said { margin: 0; display: flex; align-items: flex-start; gap: 6px; font-size: 12.5px; line-height: 1.4; color: var(--bad); overflow-wrap: anywhere; min-width: 0; }
  .said :global(svg) { flex: none; margin-top: 2px; }
  .said > span { min-width: 0; }
  .wstop { margin: 0; font-size: 12px; line-height: 1.45; color: var(--warn-text, var(--warn)); overflow-wrap: anywhere; }
  .acts { display: flex; justify-content: flex-end; align-items: center; gap: 8px; flex-wrap: wrap; }
  .acts button { white-space: normal; height: auto; min-height: 32px; text-align: center; }
  /* a finger, or a window as narrow as a phone: every press 44 px high (the one rule of the presses) */
  @media (any-pointer: coarse), (max-width: 599px) { .weng .chk, .wany-swl, .wfirst select, .wmoved button, .roles button, .acts button, .soul-link, .tplr > .browse { min-height: 44px; } .weng .chk { align-items: center; } .acts button { min-width: 96px; } }
  @media (pointer: coarse) {
    .rad, .rad.inline { min-height: 44px; align-items: center; }
    .rad input { margin-top: 0; }
  }
</style>
