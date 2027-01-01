<script module lang="ts">
  type EditorTab = 'agents' | 'routines';
  type EditorDraft = { value: Record<string, unknown>; baseline: string };
  // Kept in this browser tab, including while the section is unmounted. No prompts or secrets are written to storage.
  const editorDrafts = new Map<string, EditorDraft>();
  const newEditors = new Set<EditorTab>();
  const lastSelection: Record<EditorTab, string | null> = { agents: null, routines: null };
</script>

<script lang="ts">
  // The "Agents" section: employees (name, brief, model, workspace, mode, memory), their routines (task, trigger —
  // schedule / webhook / event / manual, budget, notifications) and runs (each one a session in the agent's workspace).
  import { untrack, onDestroy, onMount, tick } from 'svelte';
  import { ui, data, money, ago, when, runIcon, runClass, msg, modelsFor, ENGINES, engineTitle, engineIcon, accountsFor, autoAccount, retiredOf } from '../state.svelte';
  import { agents, type AgentDef, type CronForm, type Routine, type Run } from '../api';
  import { logic } from '../logic.svelte';
  import { toast } from '../toast.svelte';
  import { notify } from '../notify.svelte';
  import { summaryOf, signingApi } from '../botJobsLite';
  import { rooms } from '../rooms.svelte';
  import { t, tn } from '../i18n';
  import Icon from '../Icon.svelte';
  import type { Snippet } from 'svelte';
  // Inside the section of bots these screens are two of its places: "Jobs" — the routines and their runs, "Roles" — the
  // templates (the former "Agents"). The catalog of skills lives in "Settings → Skills": a role keeps its checkboxes, and
  // a link leads there. `head` — the section's title and its switch.
  let { group = null, head }: { group?: 'tasks' | 'roles' | null; head?: Snippet } = $props();
  type Tab = 'agents' | 'routines' | 'runs';
  const GROUP: Record<'tasks' | 'roles', Tab[]> = { tasks: ['routines', 'runs'], roles: ['agents'] };
  const TABS = $derived<[Tab, string][]>(([['agents', group ? t('bots.tabRoles') : t('rt.tabAgents')], ['routines', t('rt.tabRoutines')], ['runs', t('rt.tabRuns')]] as [Tab, string][]).filter(([k]) => !group || GROUP[group].includes(k)));
  const PRESETS = $derived<[string, string][]>([['0 3 * * *', t('rt.preDaily')], ['0 9 * * 1-5', t('rt.preWeekdays')], ['0 * * * *', t('rt.preHourly')], ['*/30 * * * *', t('rt.preHalfHour')], ['0 8 * * 1', t('rt.preMonday')]]);
  const EVENTS = ['', 'agent', 'app', 'update', 'workspace', 'project', 'grant', 'system', 'host'];
  // Codex: the union of the GPT-6/5.6 line levels from model/list (Luna has no ultra — agentd does not send a foreign level and leaves a note); Claude — as in
  // the composer; Antigravity — agy's own levels (agentd agy.rs EFFORTS)
  const EFFORTS: Record<string, string[]> = { claude: ['', 'low', 'medium', 'high', 'xhigh', 'max', 'ultracode'], codex: ['', 'low', 'medium', 'high', 'xhigh', 'max', 'ultra'], pi: [''], antigravity: ['', 'low', 'medium', 'high', 'xhigh', 'max'] };
  // the engines an agent runs on (the service's routines.rs PROVIDERS); a retired one stays on an agent saved with it and is
  // named in its card until the owner picks another
  const PROVIDERS = ENGINES.filter(e => ['claude', 'codex', 'pi', 'antigravity'].includes(e.id));
  // Antigravity's models as its composer offers them (agentd agy.rs `agy_caps`): an account's own models (`agy models`, kept
  // with the account), otherwise the gate catalog of the agent's workspace without image and video models, Claude → GPT →
  // Gemini → the rest → Devin. An agent with no account of its own runs on the one the core picks for the workspace (a Google
  // sign-in when there is one, `autoAccount`): the card offers that account's models and names it in the account field
  // The models of the other engines come from the same catalog (`modelsFor`): the chat models of the engine's channel, as the
  // proxy lists them today
  $effect(() => { if (aForm.workspace) void data.loadGateCatalog(aForm.workspace); });
  function agyModels(account?: string | null, ws?: string): string[] {
    const own = account ? data.accounts.find(a => a.id === account)?.models ?? [] : [];
    if (own.length) return own;
    const rank = (id: string) => (id.startsWith('devin/') ? 4 : id.startsWith('claude-') ? 0 : id.startsWith('gpt-') ? 1 : id.startsWith('gemini-') ? 2 : 3);
    // the kind is the core's (speech, images, music and special-purpose models are no chat models)
    return [...new Set((data.gateCatalog[ws ?? ''] ?? []).filter(m => (m.kind ?? 'chat') === 'chat').map(m => m.id))].filter(id => !/-dd-/i.test(id)).sort((a, b) => rank(a) - rank(b) || a.localeCompare(b));
  }
  const agyAuto = $derived.by(() => (aForm.provider === 'antigravity' && !aForm.account ? autoAccount('antigravity', aForm.workspace) : null));
  /** The model list of the agent card; Antigravity's comes later than the card opens (or from another account), so its saved
   *  model stays in it even when the list does not have it. */
  const modelsOf = $derived.by(() => {
    // the model the agent is saved with stays in the list of its own engine while the card is edited
    const was = data.agentsList.find(a => a.id === aForm.id); const saved = was && was.provider === aForm.provider ? was.model : null;
    if (aForm.provider !== 'antigravity') return modelsFor(aForm.provider, aForm.workspace, saved, aForm.model);
    const l = agyModels(aForm.account || agyAuto?.id, aForm.workspace); const kept = [...new Set([saved, aForm.model].filter((m): m is string => !!m && !l.includes(m)))];
    return kept.length ? [...kept, ...l] : l;
  });
  const blankAgent = (): Partial<AgentDef> => ({ name: '', brief: '', provider: 'claude', model: '', account: '', workspace: data.running[0]?.name ?? '', mode: 'ask', effort: '', rules: { allow: [], deny: [] }, memory: '', remember: true, place: '', can_mail: false, can_routine: true, memory_budget: 6000, reflect: false, skills: [] });
  const lines = (s: string) => s.split('\n').map(x => x.trim()).filter(Boolean);
  const blankRoutine = (): Partial<Routine> => ({ name: '', agent: data.agentsList[0]?.id ?? '', prompt: '', trigger: { kind: 'schedule', cron: '0 9 * * 1-5', event: '', contains: '' }, budget: { run_usd: 1, day_usd: 5 }, notify: 'ask_error', enabled: true, mode: '', retries: true, overlap: 'skip', on_question: 'wait' });
  // The overlap rule a routine starts with follows its trigger: a schedule asks for the same work again, so the next turn
  // is skipped while the previous one is going; a webhook or an event brings its own data, and skipping would lose it.
  // Changing the trigger moves the rule along while it is still the default of the trigger and the owner has not picked it
  // by hand in this card.
  const defOverlap = (kind?: string) => (kind === 'schedule' ? 'skip' : 'parallel');
  let overlapPickedIn = '';
  function pickTrigger(kind: string) { const trig = rForm.trigger!; if (overlapPickedIn !== activeKey && rForm.overlap === defOverlap(trig.kind)) rForm.overlap = defOverlap(kind); trig.kind = kind as typeof trig.kind; }
  let aForm = $state<Partial<AgentDef>>(blankAgent());
  /** The three modes mean other things for Antigravity (headless agy cannot ask; only "bypass" skips every
  check) */
  const agyModes = $derived(aForm.provider === 'antigravity');
  let rForm = $state<Partial<Routine>>(blankRoutine());
  let drafting = $state(false);
  let fresh = $state(false);
  let busy = $state(false);
  let running = $state(false);
  let activeKey = $state(''); let baseline = $state('');
  // (a tab remembered from before — "Skills" — gives way to the first of the place, below)
  const tab = $derived(ui.routinesTab === 'skills' ? 'agents' : ui.routinesTab);
  const selAgent = $derived(data.agentsList.find(a => a.id === ui.routinesSel) ?? null);
  const selRoutine = $derived(data.routines.find(r => r.id === ui.routinesSel) ?? null);
  const clone = <T,>(value: T): T => JSON.parse(JSON.stringify(value));
  // (`signed` is the service's to set, by its own routes: no edit sends it, and it makes no draft unsaved)
  const clean = <T extends object>(o: T): Partial<T> => Object.fromEntries(Object.entries(o).filter(([k]) => !['routines', 'last_run', 'agent_name', 'workspace_name', 'schedule_text', 'schedule_form', 'next_at', 'last', 'created_at', 'updated_at', 'last_run_at', 'last_status', 'token', 'reflected_at', 'agents', 'source', 'signed'].includes(k))) as Partial<T>;
  const currentForm = () => tab === 'agents' ? aForm : rForm;
  const signature = (form: object) => JSON.stringify(clean(form));
  const dirty = $derived(tab !== 'runs' && !!activeKey && signature(currentForm()) !== baseline);
  const editorVisible = $derived(fresh || (tab === 'agents' ? !!aForm.id && !!activeKey : tab === 'routines' ? !!rForm.id && !!activeKey : false));
  function rememberCurrent() { if (activeKey && tab !== 'runs') editorDrafts.set(activeKey, { value: clone(currentForm()) as Record<string, unknown>, baseline }); }
  function setForm(tb: EditorTab, form: Record<string, unknown>) { if (tb === 'agents') aForm = form; else rForm = form; }
  // A refresh updates clean editors, but never replaces a dirty draft, even when list membership changes.
  $effect(() => {
    const id = ui.routinesSel; const tb = tab;
    const found = tb === 'agents' ? data.agentsList.find(a => a.id === id) : tb === 'routines' ? data.routines.find(r => r.id === id) : null;
    // a routine saved before the run policies appeared opens with their defaults, not with empty choices
    const server = found ? { ...(tb === 'routines' ? { retries: true, overlap: defOverlap((found as Routine).trigger?.kind), on_question: 'wait' } : {}), ...(clone(found) as unknown as Record<string, unknown>) } : null;
    untrack(() => {
      if (tb === 'runs') return;
      const key = `${tb}:${id ?? 'new'}`; const cached = editorDrafts.get(key);
      if (key === activeKey && (dirty || busy || running)) return;
      const useDraft = cached && cached.baseline !== signature(cached.value);
      const value = useDraft ? cached.value : server ?? cached?.value;
      fresh = id === null && newEditors.has(tb);
      if (!value && !fresh) { activeKey = ''; baseline = ''; return; }
      const initial = value ?? (tb === 'agents' ? blankAgent() : blankRoutine());
      setForm(tb, clone(initial) as Record<string, unknown>); activeKey = key;
      baseline = useDraft ? cached.baseline : signature(initial);
      lastSelection[tb] = id;
    });
  });
  $effect(() => { if (activeKey && tab !== 'runs') { const value = clone(currentForm()) as Record<string, unknown>; const saved = baseline; untrack(() => editorDrafts.set(activeKey, { value, baseline: saved })); } });
  // a place of the section of bots shows its own tabs only: the one remembered from another place gives way to its first
  $effect(() => { const g = group; const cur = ui.routinesTab; if (cur === 'skills' || (g && !GROUP[g].includes(cur))) untrack(() => switchTab(g ? GROUP[g][0] : 'agents')); });
  onDestroy(rememberCurrent);
  function select(id: string) { rememberCurrent(); if (tab !== 'runs') lastSelection[tab] = id; ui.routinesSel = id; fresh = false; shownKey = null; }
  function switchTab(next: Tab) { if (next === ui.routinesTab) return; rememberCurrent(); ui.routinesTab = next; ui.routinesSel = next === 'runs' ? null : lastSelection[next]; fresh = next !== 'runs' && ui.routinesSel === null && newEditors.has(next); activeKey = ''; }
  function startNew() { if (busy || running) return; rememberCurrent(); if (tab === 'runs') switchTab('routines'); const tb = ui.routinesTab as EditorTab; newEditors.add(tb); lastSelection[tb] = null; ui.routinesSel = null; fresh = true; const key = `${tb}:new`; const cached = editorDrafts.get(key); const value = cached?.value ?? (tb === 'agents' ? blankAgent() : blankRoutine()); setForm(tb, clone(value) as Record<string, unknown>); activeKey = key; baseline = cached?.baseline ?? signature(value); }
  function discard() {
    if (busy || running || (dirty && !window.confirm(t('sx.discardConfirm')))) return;
    editorDrafts.delete(activeKey);
    if (fresh && tab !== 'runs') { newEditors.delete(tab); fresh = false; activeKey = ''; baseline = ''; }
    else { const saved = tab === 'agents' ? selAgent : selRoutine; if (saved && tab !== 'runs') { setForm(tab, clone(saved) as unknown as Record<string, unknown>); baseline = signature(saved); } }
  }
  function committed(tb: EditorTab, saved: AgentDef | Routine, key: string, sent: string) {
    const id = saved.id;
    const current = activeKey === key && tab === tb ? currentForm() : editorDrafts.get(key)?.value;
    const value = current && signature(current) !== sent ? { ...clone(current), id } : clone(saved);
    const savedBaseline = signature(saved); const nextKey = `${tb}:${id}`;
    editorDrafts.set(nextKey, { value: value as Record<string, unknown>, baseline: savedBaseline }); if (nextKey !== key) editorDrafts.delete(key);
    newEditors.delete(tb);
    if (activeKey === key && tab === tb) { setForm(tb, value as Record<string, unknown>); baseline = savedBaseline; activeKey = nextKey; ui.routinesSel = id; lastSelection[tb] = id; fresh = false; }
  }
  async function saveAgent() {
    if (busy || drafting || !aForm.name?.trim()) return null; busy = true; const snapshot = clone(aForm); const key = activeKey; const sent = signature(snapshot);
    try {
      const body = clean(snapshot) as Partial<AgentDef>;
      // Only what the owner changed goes to the server. The card used to send every field, and the memory lines and skills
      // that runs had added while it was open with edits were written over by the stale copy.
      const base = snapshot.id ? JSON.parse(baseline || '{}') as Record<string, unknown> : null;
      const changed = base ? Object.fromEntries(Object.entries(body).filter(([k, v]) => JSON.stringify(v) !== JSON.stringify(base[k]))) as Partial<AgentDef> : body;
      const saved = snapshot.id ? await agents.agentUpdate(snapshot.id, changed) : await agents.agentCreate(body);
      committed('agents', saved, key, sent); data.agentsList = [...data.agentsList.filter(a => a.id !== saved.id), saved];
      await data.loadRoutines(); toast(t('rt.saved')); return saved;
    } catch (e) { toast(msg(e), 'bad'); return null; } finally { busy = false; }
  }
  async function deleteAgent() {
    if (busy || running || !aForm.id || !window.confirm(t('rt.deleteAgentConfirm', { name: aForm.name }))) return; const id = aForm.id; const key = activeKey; busy = true;
    try { await agents.agentDelete(id); editorDrafts.delete(key); lastSelection.agents = null; if (activeKey === key) { ui.routinesSel = null; fresh = false; activeKey = ''; } await data.loadRoutines(); toast(t('toast.removed'), 'info'); } catch (e) { toast(msg(e), 'bad'); } finally { busy = false; }
  }
  async function draft() {
    if (busy || running || drafting) return; const description = window.prompt(t('rt.draftPrompt')); if (!description?.trim()) return; const key = activeKey; const workspace = aForm.workspace; const original = { name: aForm.name, brief: aForm.brief };
    drafting = true;
    try { const d = await agents.agentDraft(description.trim(), workspace || undefined); if (activeKey === key) { if (aForm.name === original.name) aForm.name = d.name; if (aForm.brief === original.brief) aForm.brief = d.brief; } else { const saved = editorDrafts.get(key); if (saved) saved.value = { ...saved.value, ...(saved.value.name === original.name ? { name: d.name } : {}), ...(saved.value.brief === original.brief ? { brief: d.brief } : {}) }; } toast(t('rt.draftDone')); } catch (e) { toast(msg(e), 'bad'); } finally { drafting = false; }
  }
  function toggleSkill(name: string) { const cur = aForm.skills ?? []; aForm.skills = cur.includes(name) ? cur.filter(x => x !== name) : [...cur, name]; }
  async function toggleMail() { try { await agents.saveSettings({ mail_paused: !data.mailPaused }); await data.loadRoutines(); } catch (e) { toast(msg(e), 'bad'); } }
  async function assign() {
    if (busy || running || drafting || !aForm.id) return;
    const prompt = window.prompt(t('rt.assignPrompt', { name: aForm.name })); if (!prompt?.trim()) return;
    const key = activeKey; const id = aForm.id; const needsSave = dirty; running = true;
    try { const saved = needsSave ? await saveAgent() : null; if (needsSave && !saved) return; const r = await agents.agentRun(saved?.id ?? id, prompt.trim()); toast(t('rt.assigned', { st: stLabel(r.run.status) }), r.run.status === 'running' ? 'ok' : 'bad'); await data.loadRoutines(); if (tab === 'agents' && (activeKey === key || activeKey === `agents:${saved?.id}`)) switchTab('runs'); } catch (e) { toast(msg(e), 'bad'); } finally { running = false; }
  }
  async function saveRoutine() {
    if (busy || !rForm.name?.trim() || !rForm.agent || !rForm.prompt?.trim()) return null; busy = true; const snapshot = clone(rForm); const key = activeKey; const sent = signature(snapshot);
    try {
      const body = clean(snapshot) as Partial<Routine>;
      const saved = snapshot.id ? await agents.routineUpdate(snapshot.id, body) : await agents.routineCreate(body);
      committed('routines', saved, key, sent); data.routines = [...data.routines.filter(r => r.id !== saved.id), saved]; await data.loadRoutines(); toast(t('rt.saved')); return saved;
    } catch (e) { toast(msg(e), 'bad'); return null; } finally { busy = false; }
  }
  async function deleteRoutine() {
    if (busy || running || !rForm.id || !window.confirm(t('rt.deleteRoutineConfirm', { name: rForm.name }))) return; const id = rForm.id; const key = activeKey; busy = true;
    try { await agents.routineDelete(id); editorDrafts.delete(key); lastSelection.routines = null; if (activeKey === key) { ui.routinesSel = null; fresh = false; activeKey = ''; } await data.loadRoutines(); toast(t('toast.removed'), 'info'); } catch (e) { toast(msg(e), 'bad'); } finally { busy = false; }
  }
  async function runNow() { if (busy || running || !rForm.id || !rForm.name?.trim() || !rForm.agent || !rForm.prompt?.trim()) return; const id = rForm.id; const needsSave = dirty; running = true; try { const saved = needsSave ? await saveRoutine() : null; if (needsSave && !saved) return; const r = await agents.routineRun(saved?.id ?? id); toast(t('rt.started', { st: stLabel(r.run.status) + (r.run.reason ? ' — ' + r.run.reason : '') }), r.run.status === 'running' ? 'ok' : 'bad'); await data.loadRoutines(); } catch (e) { toast(msg(e), 'bad'); } finally { running = false; } }
  const hookUrl = (token?: string) => (token ? `${location.origin}/agents/api/hooks/${token}` : '');
  async function copyHook() { try { await navigator.clipboard.writeText(hookUrl(rForm.token)); toast(t('rt.copied'), 'info'); } catch {} }
  // the schedules run on the owner's clock (settings.timezone); a browser in another zone can take it over
  const browserZone = Intl.DateTimeFormat().resolvedOptions().timeZone;
  const offsetText = (min: number) => { const a = Math.abs(min); return `${min < 0 ? '−' : '+'}${Math.floor(a / 60)}${a % 60 ? ':' + String(a % 60).padStart(2, '0') : ''}`; };
  const zoneLine = $derived(data.routinesZone.name ? t('rr.zone', { zone: data.routinesZone.name, offset: offsetText(data.routinesZone.offset) }) : t('rr.zoneServer', { offset: offsetText(data.routinesZone.offset) }));
  async function setZone() { try { await agents.saveSettings({ timezone: browserZone }); await data.loadRoutines(); toast(t('rr.zoneSet', { zone: browserZone })); } catch (e) { toast(msg(e), 'bad'); } }
  // the signing of the webhook — while the record says `signed` (a service from before has no such field). A new key is shown once, here,
  // until another routine is picked; it is kept nowhere — a reload has it no more
  const sigKnown = $derived(typeof selRoutine?.signed === 'boolean');
  let shownKey = $state<{ routine: string; key: string } | null>(null);
  let signing = $state(false);
  let sigErr = $state('');
  async function sign(renew: boolean) {
    const id = rForm.id; if (!id || signing || (renew && !window.confirm(t('bj.sig.renewConfirm')))) return;
    signing = true; sigErr = ''; copyFailed = false;
    try {
      const r = (await signingApi.sign(id)) as { signing_key?: unknown } | null; const key = typeof r?.signing_key === 'string' && /^[0-9a-f]{16,128}$/i.test(r.signing_key) ? r.signing_key : '';
      if (key) shownKey = { routine: id, key }; else sigErr = t('bj.sig.failed', { why: t('bj.badAnswer') });
      await data.loadRoutines();
    } catch (e) { sigErr = t('bj.sig.failed', { why: msg(e) }); } finally { signing = false; }
  }
  async function unsign() {
    const id = rForm.id; if (!id || signing || !window.confirm(t('bj.sig.offConfirm'))) return;
    signing = true; sigErr = '';
    try { await signingApi.unsign(id); shownKey = null; await data.loadRoutines(); } catch (e) { sigErr = t('bj.sig.failed', { why: msg(e) }); } finally { signing = false; }
  }
  let keyEl = $state<HTMLElement | null>(null);
  let copyFailed = $state(false);
  /** "Copy": the key is shown once — a clipboard that refuses (no permission, a page that is not secure) is said at the key, and the key is
   *  selected and in view for the owner to copy himself */
  async function copyKey() {
    if (!shownKey) return; copyFailed = false;
    try { await navigator.clipboard.writeText(shownKey.key); toast(t('bj.sig.copied'), 'info'); }
    catch { copyFailed = true; await tick(); if (keyEl) { keyEl.scrollIntoView({ block: 'nearest' }); getSelection()?.selectAllChildren(keyEl); } }
  }
  async function rotateHook() {
    if (busy || running || !rForm.id || !window.confirm(t('rr.rotateConfirm'))) return;
    try { const r = await agents.routineToken(rForm.id); rForm.token = r.token; await data.loadRoutines(); toast(t('rr.rotated'), 'info'); } catch (e) { toast(msg(e), 'bad'); }
  }
  const stLabel = (st: string) => t(`rt.st.${st}`);
  /** "Manage skills": the catalog is in "Settings → Skills" */
  function toSkills() { ui.settingsTab = 'skills'; ui.section = 'settings'; ui.popen = false; }
  // the jobs of the bots live with the bots, in each one's "Work" — here, over the routines, a line that says so, with the way to the bots that have
  // some (`jobs` of their records); a service that does not name `bot_jobs` — no line
  const jobBots = $derived(group === 'tasks' && data.knows('bot_jobs') === true ? data.bots.filter(b => summaryOf(b)) : null);
  // …and the rooms whose own schedule is on: their list is read as this tab opens — it follows the hub only while "Bots" are on the screen
  const roomJobs = $derived(group === 'tasks' && data.knows('room_jobs') === true), jobRooms = $derived(roomJobs ? (rooms.list ?? []).filter(r => r.jobs > 0 && !r.problem) : []);
  $effect(() => { if (roomJobs) untrack(() => void rooms.read()); });
  // A schedule is named and looked ahead by the service's own code: for a saved routine the service sends the form with
  // the list, for one being typed the same code answers here, as the module of shared logic.
  onMount(() => { void logic.load(); });
  /** The form of an expression by the module; `null` while it is not up or for what is not a schedule. */
  const formOf = (expr = ''): CronForm | null => { const a = logic.cron(expr, 0, 0, []); return a?.valid ? a.form : null; };
  const trLabel = (r: Partial<Routine>) => r.trigger?.kind === 'schedule' ? formText(r.schedule_form ?? formOf(r.trigger.cron), r.trigger.cron) : t(`rt.tr.${r.trigger?.kind ?? 'manual'}`) + (r.trigger?.kind === 'event' && r.trigger.event ? ` ${r.trigger.event}` : '');
  /** Schedule label by its form; a schedule with no common form, or one whose form is not known yet, is shown as written. */
  function formText(f: CronForm | null | undefined, expr = ''): string {
    const two = (n: number) => String(n).padStart(2, '0');
    switch (f?.kind) {
      case 'daily': return t('rt.cronDaily', { t: `${two(f.hour)}:${two(f.minute)}` });
      case 'weekdays': return t('rt.cronWeekdays', { t: `${two(f.hour)}:${two(f.minute)}` });
      case 'weekend': return t('rt.cronWeekend', { t: `${two(f.hour)}:${two(f.minute)}` });
      case 'hourly': return t('rt.cronHourly', { m: two(f.minute) });
      case 'every_minutes': return t('rt.cronEveryMin', { n: f.n });
      case 'every_hours': return t('rt.cronEveryH', { n: f.n });
      default: return expr;
    }
  }
  /** What the schedule in the form will do, told as it is typed: `bad` — not a schedule; `never` — a schedule that does
   *  not fire within 60 days; otherwise its label and the next firing minutes on the clock the schedules run on (none for a
   *  routine that is switched off). `null` — the module is not up: the line shows what the server said of the saved
   *  routine, as before. */
  // as many as the service's table of offsets reaches (agents/src/routines.rs PREVIEW_RUNS): raise both together
  const PREVIEW_RUNS = 3;
  const cronPreview = $derived.by(() => {
    if (rForm.trigger?.kind !== 'schedule') return null;
    const expr = rForm.trigger.cron ?? '';
    const zone = data.routinesZone;
    const a = logic.cron(expr, Date.now() / 1000 + zone.skew, PREVIEW_RUNS, zone.offsets);
    if (!a) return null;
    if (!a.valid) return { state: 'bad' as const, label: '', next: [] as number[] };
    return { state: a.next.length ? 'ok' as const : 'never' as const, label: formText(a.form, expr.trim()), next: rForm.enabled === false ? [] : a.next };
  });
  const agentName = (id?: string) => data.agentsList.find(a => a.id === id)?.name ?? '—';
  const dur = (r: Run) => `${Math.max(0, Math.round(((r.ended_at ?? Date.now() / 1000) - r.started_at) / 60))} ${t('rt.min')}`;
  const unread = $derived(data.routinesUnread);
  const history = $derived(rForm.id ? data.runs.filter(r => r.routine === rForm.id) : []);
</script>

{#snippet draftNotice()}
  {#if dirty}<div class="draft-notice" role="status"><span><b>{t('sx.unsaved')}</b><span class="hint">{t('sx.draftSaved')}</span></span><button class="sm ghost" disabled={busy || running} onclick={discard}>{t('sx.discard')}</button></div>{/if}
{/snippet}

{#snippet runRow(r: Run, withWho: boolean)}
  <div class="tr" data-run={r.id}>
    <span class="ic {runClass(r.status)}" title={stLabel(r.status)}><Icon name={runIcon(r.status)} size="s" /></span>
    <span class="when muted sm num">{when(r.started_at)}</span>
    <span class="who">{#if withWho}<b>{r.routine_name ?? r.agent_name}</b> · {r.agent_name} · {r.project} ·{' '}{/if}{stLabel(r.status)}{#if r.attempt}{' '}· {t('rr.attempt', { n: r.attempt })}{/if}{#if r.retry_at}{' '}· <span class="retry-at">{t('rr.retryAt', { t: when(r.retry_at) })}</span>{/if}{#if r.status !== 'skipped'}{' '}· {dur(r)} · {money(r.cost_usd)}{/if}{' '}· <span class="muted">{t(`rt.tr.${r.trigger}`)}{#if r.trigger === 'mail'}{' '}{r.from_agent ? t('rt.fromAgent', { name: agentName(r.from_agent) }) : t('rt.fromOwner')}{/if}</span></span>
    <span>{#if r.session}<button class="xs ghost" onclick={() => ui.goto({ project: r.project, kind: 'session', id: r.session! })}>{t('rt.openSession')} <Icon name="arrowUR" size="s" /></button>{/if}</span>
    {#if r.summary || r.reason}<span class="sum" title={r.summary ?? r.reason ?? ''}>{r.summary || r.reason}</span>{/if}
  </div>
{/snippet}

<main class="main routines-main">
  <div class="top rt-top" class:in-bots={!!head}>
    <button class="icon ghost burger" aria-label={t('nav.sections')} onclick={() => (ui.popen = !ui.popen)}><Icon name="menu" /></button>
    {#if head}{@render head()}{:else}<div class="title"><h1>{t('rt.title')}</h1><span class="muted sm hide-m">· {t('rt.hint')}</span></div>{/if}
    <!-- (a place of one tab — "Roles" — shows no switch of one button) -->
    {#if TABS.length > 1}<span class="seg">{#each TABS as [k, l] (k)}<button class:active={tab === k} aria-pressed={tab === k} onclick={() => switchTab(k)}>{l}</button>{/each}</span>{/if}
    <span class="sp"></span>
    {#if tab === 'agents'}<span class="inl hide-m mailsw" title={t('rt.mailHint')}><button class="switch" class:on={!data.mailPaused} aria-pressed={!data.mailPaused} aria-label={t('rt.mailHint')} onclick={toggleMail}></button><span class="muted sm">{data.mailPaused ? t('rt.mailPaused') : t('rt.mailOn')}</span></span>{/if}
    {#if tab !== 'runs'}<button class="sm primary" disabled={busy || running || drafting} aria-label={tab === 'agents' ? t('rt.newAgent') : t('rt.newRoutine')} onclick={startNew}><Icon name="plus" size="s" /> <span class="hide-m">{tab === 'agents' ? t('rt.newAgent') : t('rt.newRoutine')}</span></button>{/if}
  </div>
  <div class="content page">
    <!-- (a list that never came: its error alone. "Showing the last loaded data", "No agents yet… Create the first one" under it read as if the owner's lists
         were gone; and of lists that have just come, while the settings alone were refused, the first of the two is untrue) -->
    {#if data.routinesError}<div class="editor-error" role="alert"><span>{#if data.routinesOld}{t('sx.loadFailed')}{' '}{/if}{data.routinesError}</span><button class="sm" disabled={data.routinesLoading} onclick={() => data.loadRoutines()}>{t('sx.retry')}</button></div>{/if}
    {#if data.routinesLoading && !data.agentsList.length && !data.routines.length && !data.skills.length}<p class="muted sm" role="status">{t('common.loading')}</p>{/if}
    {#if tab === 'agents'}
      <div class="rt">
        <div class="rt-list">
          {#each data.agentsList as a (a.id)}
            <button class="rt-item card-s" class:active={ui.routinesSel === a.id} data-agent={a.id} onclick={() => select(a.id)}>
              <span class="av {a.provider}"><Icon name={engineIcon(a.provider)} size="s" /></span>
              <span class="nm">{a.name}</span>
              <span class="st">{#if a.last_run}<span class="dot {runClass(a.last_run.status)}"></span> {ago(a.last_run.started_at)}{:else}{t('rt.neverAgent')}{/if}</span>
              <span class="sub">{engineTitle(a.provider)}{a.model ? ' · ' + a.model : ''} · {a.workspace} · {t(`rt.mode${a.mode === 'ask' ? 'Ask' : a.mode === 'auto' ? 'Auto' : 'Bypass'}`)} · {tn('rt.routines', a.routines ?? 0)}</span>
              {#if a.brief}<span class="brief">«{a.brief}»</span>{/if}
            </button>
          {/each}
          {#if !data.agentsList.length && !unread.agents}<div class="empty card-s"><span class="ic"><Icon name="claude" size="l" /></span><b>{t('rt.noAgents')}</b><span>{t('rt.noAgentsHint')}</span></div>{/if}
        </div>
        {#if editorVisible}
          <div class="card-s fs rt-form">
            <h3>{aForm.id ? aForm.name : t('rt.newAgent')}</h3>
            {@render draftNotice()}
            <fieldset class="frm" disabled={busy || running}>
              <span>{t('rt.name')}</span><input class="sm" aria-label={t('rt.name')} bind:value={aForm.name} placeholder={t('rt.phName')} />
              <span>{t('rt.provider')}</span><span class="stack" style="gap: 4px"><span class="radios">{#each PROVIDERS as e (e.id)}<label><input type="radio" name="prov" value={e.id} bind:group={aForm.provider} /> {e.title}</label>{/each}</span>{#if retiredOf(aForm.provider)}<span class="hint retired" role="note">{t('rt.retired', { name: retiredOf(aForm.provider) })}</span>{/if}</span>
              <span>{t('rt.model')}</span><select class="sm" aria-label={t('rt.model')} bind:value={aForm.model}><option value="">{t('rt.modelDefault')}</option>{#each modelsOf as m (m)}<option value={m}>{m}</option>{/each}</select>
              <span>{t('rt.account')}</span><select class="sm" aria-label={t('rt.account')} bind:value={aForm.account}><option value="">{agyAuto ? t('rt.accountAuto', { label: agyAuto.label }) : t('rt.accountGate')}</option>{#each accountsFor(aForm.provider) as acc (acc.id)}<option value={acc.id}>{acc.label}</option>{/each}</select>
              <span>{t('rt.workspace')}</span><select class="sm" aria-label={t('rt.workspace')} bind:value={aForm.workspace}>{#each data.projects as p (p.name)}<option value={p.name}>{p.name}{p.status !== 'running' ? ` (${p.status})` : ''}</option>{/each}</select>
              <span>{t('rt.mode')}</span><span class="radios"><label title={t(agyModes ? 'rt.modeAskHintAgy' : 'rt.modeAskHint')}><input type="radio" name="mode" value="ask" bind:group={aForm.mode} /> {t('rt.modeAsk')}</label><label title={t(agyModes ? 'rt.modeAutoHintAgy' : 'rt.modeAutoHint')}><input type="radio" name="mode" value="auto" bind:group={aForm.mode} /> {t('rt.modeAuto')}</label><label title={t(agyModes ? 'rt.modeBypassHintAgy' : 'rt.modeBypassHint')}><input type="radio" name="mode" value="bypass" bind:group={aForm.mode} /> {t('rt.modeBypass')}</label></span>
              <span>{t('rt.effort')}</span><select class="sm" aria-label={t('rt.effort')} bind:value={aForm.effort}>{#each EFFORTS[aForm.provider ?? 'claude'] ?? [''] as e (e)}<option value={e}>{e || 'auto'}</option>{/each}</select>
              <span>{t('rt.brief')}<div class="hint">{t('rt.briefHint')}</div></span><span class="stack" style="gap: 6px"><textarea aria-label={t('rt.brief')} bind:value={aForm.brief} placeholder={t('rt.phBrief')}></textarea><span class="inl"><button class="xs draft" disabled={drafting} onclick={draft}><Icon name="sparkles" size="s" /> {t('rt.draft')}{drafting ? '…' : ''}</button></span></span>
              {#if aForm.provider === 'claude' || aForm.provider === 'antigravity'}
                <span>{t('rt.rules')}<div class="hint">{t('rt.rulesHint')}</div></span>
                <span class="stack" style="gap: 6px">
                  <textarea class="mem" rows="3" aria-label={t('sx.allowRules')} placeholder="Bash(npm test:*)&#10;Read&#10;Edit" value={(aForm.rules?.allow ?? []).join('\n')} oninput={(e) => (aForm.rules = { allow: lines((e.target as HTMLTextAreaElement).value), deny: aForm.rules?.deny ?? [] })}></textarea>
                  <span class="hint">{t('rt.rulesDeny')}</span>
                  <textarea class="mem" rows="2" aria-label={t('sx.denyRules')} placeholder="Bash(git push:*)" value={(aForm.rules?.deny ?? []).join('\n')} oninput={(e) => (aForm.rules = { allow: aForm.rules?.allow ?? [], deny: lines((e.target as HTMLTextAreaElement).value) })}></textarea>
                </span>
              {/if}
              <span>{t('rt.memory')}<div class="hint">{t('rt.memoryHint')}</div></span><textarea class="mem memory" aria-label={t('rt.memory')} bind:value={aForm.memory}></textarea>
              <span></span><label class="row" style="gap: 8px; cursor: pointer"><input type="checkbox" bind:checked={aForm.remember} /> {t('rt.remember')}</label>
              <span>{t('rt.memoryBudget')}</span><span class="inl"><input class="sm num" type="number" min="500" max="20000" step="500" aria-label={t('rt.memoryBudget')} bind:value={aForm.memory_budget} /><label class="row" style="gap: 8px; cursor: pointer"><input type="checkbox" bind:checked={aForm.reflect} /> {t('rt.reflect')}</label></span>
              <span>{t('rt.place')}<div class="hint">{t('rt.placeHint')}</div></span><input class="sm mono place" aria-label={t('rt.place')} bind:value={aForm.place} placeholder="apps/site" />
              <span>{t('rt.rights')}</span><span class="stack" style="gap: 4px"><label class="row" style="gap: 8px; cursor: pointer"><input type="checkbox" class="can-mail" bind:checked={aForm.can_mail} /> {t('rt.canMail')}</label><label class="row" style="gap: 8px; cursor: pointer"><input type="checkbox" class="can-routine" bind:checked={aForm.can_routine} /> {t('rt.canRoutine')}</label></span>
              <span>{t('rt.skills')}<div class="hint">{t('rt.skillsHint')}</div><button type="button" class="lnk skills-manage" onclick={toSkills}>{t('skl.manage')}</button></span>
              <span class="stack skills" style="gap: 4px">
                {#each data.skills as k (k.name)}<label class="row" style="gap: 8px; cursor: pointer" title={k.description}><input type="checkbox" data-skill={k.name} checked={(aForm.skills ?? []).includes(k.name)} onchange={() => toggleSkill(k.name)} /> <span class="mono">{k.name}</span><span class="muted sm"> — {k.description}</span></label>{/each}
                {#if !data.skills.length && !unread.skills}<span class="hint">{t('rt.noSkills')}</span>{/if}
              </span>
            </fieldset>
            <div class="acts"><button class="sm primary" disabled={busy || running || drafting || !aForm.name?.trim()} onclick={saveAgent}>{aForm.id ? t('common.save') : t('rt.create')}</button>{#if aForm.id}<button class="sm" disabled={busy || running || drafting || !aForm.name?.trim()} onclick={assign}><Icon name="send" size="s" /> {running ? t('sx.running') : dirty ? t('sx.saveAssign') : t('rt.assign')}</button>{/if}<span class="sp"></span>{#if aForm.id}<button class="sm ghost danger" disabled={busy || running} onclick={deleteAgent}>{t('rt.deleteAgent')}</button>{:else}<button class="sm ghost" disabled={busy || running} onclick={discard}>{t('rt.cancel')}</button>{/if}</div>
          </div>
        {/if}
      </div>
    {:else if tab === 'routines'}
      <div class="rt">
        <div class="rt-list">
          {#if jobBots}<p class="hint bot-jobs" data-bot-jobs-line>{#if jobBots.length}{t('bj.tab.with')}{#each jobBots as b, i (b.id)}{i ? ', ' : ' '}<button type="button" class="lnk" data-bot-jobs-link={b.id} aria-label={t('bj.tab.open', { name: b.name })} onclick={() => { ui.openBot(b.id); ui.showBotView('work'); }}>{b.name}</button>{/each}{:else}{t('bj.tab.line')}{/if}</p>{/if}
          {#if jobRooms.length}<p class="hint bot-jobs" data-room-jobs-line>{t('rm.tab.jobs')}{#each jobRooms as r, i (r.id)}{i ? ', ' : ' '}<button type="button" class="lnk" data-room-jobs-link={r.id} aria-label={t('rm.tab.open', { room: r.name })} onclick={() => ui.openRoom(r.id, { page: 'jobs' })}>{r.name}</button>{/each}</p>{/if}
          {#each data.routines as r (r.id)}
            <button class="rt-item card-s" class:active={ui.routinesSel === r.id} data-routine={r.id} onclick={() => select(r.id)}>
              <span class="dot {r.enabled ? (r.last?.status === 'running' ? 'working' : 'ok') : ''}"></span>
              <span class="nm">{r.name}</span>
              <span class="st">{#if r.last}<span class="dot {runClass(r.last.status)}"></span> {ago(r.last.started_at)} · {money(r.last.cost_usd)}{:else}{t('rt.never')}{/if}</span>
              <span class="sub">{r.agent_name} · {r.workspace} · {trLabel(r)}{#if r.next_at}{' '}· {t('rt.next')} {when(r.next_at)}{/if}{#if !r.enabled}{' '}· {t('rt.disabled')}{/if}</span>
            </button>
          {/each}
          {#if !data.routines.length && !unread.routines}<div class="empty card-s"><span class="ic"><Icon name="repeat" size="l" /></span><b>{t('rt.noRoutines')}</b><span>{t('rt.noRoutinesHint')}</span></div>{/if}
        </div>
        {#if editorVisible}
          <div class="card-s fs rt-form">
            <h3>{rForm.id ? rForm.name : t('rt.newRoutine')}</h3>
            {#if !data.agentsList.length && !unread.agents}<p>{t('rt.noAgentsForRoutine')}</p>{/if}
            {@render draftNotice()}
            <fieldset class="frm" disabled={busy || running}>
              <span>{t('rt.routineName')}</span><input class="sm" aria-label={t('rt.routineName')} bind:value={rForm.name} placeholder={t('rt.phRoutine')} />
              <span>{t('rt.agent')}</span><select class="sm" aria-label={t('rt.agent')} bind:value={rForm.agent}>{#each data.agentsList as a (a.id)}<option value={a.id}>{a.name} · {a.workspace}</option>{/each}</select>
              <span>{t('rt.prompt')}<div class="hint">{t('rt.promptHint')}</div></span><textarea aria-label={t('rt.prompt')} bind:value={rForm.prompt} placeholder={t('rt.phPrompt')}></textarea>
              <span>{t('rt.trigger')}</span>
              <span class="stack" style="gap: 8px">
                <span class="radios">{#each [['schedule', t('rt.trSchedule')], ['webhook', t('rt.trWebhook')], ['event', t('rt.trEvent')], ['manual', t('rt.trManual')]] as [k, l] (k)}<label><input type="radio" name="trig" value={k} checked={rForm.trigger?.kind === k} onchange={() => pickTrigger(k)} /> {l}</label>{/each}</span>
                {#if rForm.trigger?.kind === 'schedule'}
                  <span class="inl"><input class="sm mono" style="width: 150px" aria-label={t('rt.trigger')} aria-invalid={cronPreview?.state === 'bad' ? 'true' : undefined} bind:value={rForm.trigger!.cron} placeholder="0 3 * * *" /><select class="sm" aria-label={t('rt.presets')} value="" onchange={(e) => { const v = (e.target as HTMLSelectElement).value; if (v) rForm.trigger!.cron = v; (e.target as HTMLSelectElement).value = ''; }}><option value="">{t('rt.presets')}</option>{#each PRESETS as [c, l] (c)}<option value={c}>{l}</option>{/each}</select>{#if cronPreview}<span class="hint cron-note" class:bad={cronPreview.state === 'bad'} class:warn={cronPreview.state === 'never'} data-cron={cronPreview.state} role="status">{#if cronPreview.state === 'bad'}{t('rt.cronBad')}{:else}{cronPreview.label}{#if cronPreview.state === 'never'}{' '}· {t('rt.cronNever')}{:else if cronPreview.next.length}{' '}· {t('rt.next')} {when(cronPreview.next[0])}{#if cronPreview.next.length > 1}{' '}· {t('rt.nextThen', { list: cronPreview.next.slice(1).map(x => when(x)).join(', ') })}{/if}{/if}{/if}</span>{:else}<span class="hint cron-note">{formText(selRoutine && selRoutine.trigger.cron === rForm.trigger?.cron ? selRoutine.schedule_form : null, rForm.trigger?.cron)}{#if selRoutine?.next_at && selRoutine.trigger.cron === rForm.trigger?.cron}{' '}· {t('rt.next')} {when(selRoutine.next_at)}{/if}</span>{/if}</span>
                  <span class="hint">{t('rt.cronHint')}</span><span class="hint zone">{zoneLine}{#if browserZone && data.routinesZone.name !== browserZone}{' '}<button class="xs ghost zone-switch" onclick={setZone}>{t('rr.zoneSwitch', { zone: browserZone })}</button>{/if}</span>
                {:else if rForm.trigger?.kind === 'webhook'}
                  {#if rForm.token}<span class="inl"><span class="hook" title={hookUrl(rForm.token)}>{hookUrl(rForm.token)}</span><button class="xs" onclick={copyHook}><Icon name="copy" size="s" /> {t('rt.copy')}</button><button class="xs ghost rotate" onclick={rotateHook}>{t('rr.rotate')}</button></span>{:else}<span class="hint">{t('rt.hookAfterSave')}</span>{/if}
                  <span class="hint">{t('rt.hookHint')}</span>
                  {#if rForm.id && rForm.token && sigKnown}
                    {@const on = !!selRoutine?.signed}
                    <span class="stack sig" data-hook-sign={on ? 'on' : 'off'} style="gap: 6px">
                      <span class="inl"><span class="hint" class:ok={on} data-hook-sign-state>{on ? t('bj.sig.signed') : t('bj.sig.unsigned')}</span>{#if on}<button class="xs ghost" data-hook-renew disabled={signing || busy} onclick={() => sign(true)}>{t('bj.sig.renew')}</button><button class="xs ghost" data-hook-unsign disabled={signing || busy} onclick={unsign}>{t('bj.sig.off')}</button>{:else}<button class="xs" data-hook-sign-on disabled={signing || busy} onclick={() => sign(false)}><Icon name="key" size="s" /> {t('bj.sig.on')}</button>{/if}</span>
                      {#if shownKey && shownKey.routine === rForm.id}<span class="sig-key" role="status" data-hook-key><span>{t('bj.sig.key')}</span><code bind:this={keyEl}>{shownKey.key}</code><button class="xs" data-hook-key-copy onclick={copyKey}><Icon name="copy" size="s" /> {t('bj.sig.copy')}</button>{#if copyFailed}<span class="hint bad" role="alert" data-hook-key-failed>{t('bj.sig.copyFailed')}</span>{/if}</span>{/if}
                      {#if sigErr}<span class="hint bad" role="alert" data-hook-sign-error>{sigErr}</span>{/if}
                      <span class="hint sig-how" data-hook-how>{t('bj.sig.how', { header: 'X-AgentVerse-Signature: sha256=<hex>' })} <code>printf %s "$BODY" | openssl dgst -sha256 -hmac "$KEY"</code>. {t('bj.sig.replay')} {t('bj.sig.services')}</span>
                    </span>
                    <span class="hint" data-hook-fence>{t('bj.sig.fence')}</span>
                  {/if}
                {:else if rForm.trigger?.kind === 'event'}
                  <span class="inl"><select class="sm" aria-label={t('rt.trEvent')} bind:value={rForm.trigger!.event}>{#each EVENTS as k (k)}<option value={k}>{k || t('rt.eventAny')}</option>{/each}</select><span class="hint">{t('rt.contains')}</span><input class="sm" style="width: 180px" aria-label={t('rt.contains')} bind:value={rForm.trigger!.contains} placeholder={t('rt.phContains')} /></span>
                {/if}
              </span>
              <span>{t('rt.budget')}<div class="hint">{t('rt.noLimit')}</div></span><span class="inl"><input class="sm num" type="number" min="0" step="0.5" aria-label={t('rt.perRun')} bind:value={rForm.budget!.run_usd} /> $ {t('rt.perRun')}<input class="sm num" type="number" min="0" step="1" aria-label={t('rt.perDay')} bind:value={rForm.budget!.day_usd} /> $ {t('rt.perDay')}</span>
              <span>{t('rt.notify')}</span><span class="radios">{#each [['ask_error', t('rt.nAskError')], ['always', t('rt.nAlways')], ['never', t('rt.nNever')]] as [k, l] (k)}<label><input type="radio" name="ntf" value={k} bind:group={rForm.notify} /> {l}</label>{/each}</span>
              <!-- where a routine tells: the device as before, and the notification channels bound to it -->
              <span>{t('ntf.where')}</span><span class="inl rt-where">{#if rForm.id}{@const where = notify.of({ scope: 'routine', project: '', routine: rForm.id, title: '' })}<span class="hint">{t('ntf.device')}{#each where as b (b.id)}{' '}· {notify.words(b)}{/each}</span><button type="button" class="xs rt-channels" onclick={() => notify.open({ scope: 'routine', project: '', routine: rForm.id!, title: rForm.name ?? '' })}><Icon name="bell" size="s" /> {t('ntf.channelsBtn')}</button>{:else}<span class="hint">{t('ntf.device')} · {t('ntf.afterSave')}</span>{/if}</span>
              <span>{t('rt.routineMode')}</span><select class="sm rmode" aria-label={t('rt.routineMode')} bind:value={rForm.mode}><option value="">{t('rt.modeAsAgent')}</option><option value="ask">{t('rt.modeAsk')}</option><option value="auto">{t('rt.modeAuto')}</option><option value="bypass">{t('rt.modeBypass')}</option></select>
              <span>{t('rr.retries')}</span><span class="inl"><button class="switch retries" class:on={rForm.retries !== false} aria-pressed={rForm.retries !== false} aria-label={t('rr.retries')} onclick={() => (rForm.retries = rForm.retries === false)}></button><span class="hint">{t('rr.retriesOn')}</span></span>
              <span>{t('rr.overlap')}</span><span class="radios">{#each [['skip', t('rr.overlapSkip')], ['parallel', t('rr.overlapParallel')]] as [k, l] (k)}<label><input type="radio" name="ovl" value={k} bind:group={rForm.overlap} onchange={() => (overlapPickedIn = activeKey)} /> {l}</label>{/each}</span>
              <span>{t('rr.question')}</span><span class="radios">{#each [['wait', t('rr.questionWait')], ['deny', t('rr.questionDeny')]] as [k, l] (k)}<label><input type="radio" name="qst" value={k} bind:group={rForm.on_question} /> {l}</label>{/each}</span>
              <span>{t('rt.enabled')}</span><span><button class="switch" class:on={rForm.enabled} aria-pressed={!!rForm.enabled} aria-label={t('rt.enabled')} onclick={() => (rForm.enabled = !rForm.enabled)}></button></span>
            </fieldset>
            <div class="acts"><button class="sm primary" disabled={busy || running || !rForm.name?.trim() || !rForm.agent || !rForm.prompt?.trim()} onclick={saveRoutine}>{rForm.id ? t('common.save') : t('rt.create')}</button>{#if rForm.id}<button class="sm" disabled={busy || running || !rForm.name?.trim() || !rForm.agent || !rForm.prompt?.trim()} onclick={runNow}><Icon name="play" size="s" /> {running ? t('sx.running') : dirty ? t('sx.saveRun') : t('rt.runNow')}</button>{/if}<span class="sp"></span>{#if rForm.id}<button class="sm ghost danger" disabled={busy || running} onclick={deleteRoutine}>{t('rt.deleteRoutine')}</button>{:else}<button class="sm ghost" disabled={busy || running} onclick={discard}>{t('rt.cancel')}</button>{/if}</div>
            {#if rForm.id}
              <div class="h-sec" style="margin-top: 8px">{t('rt.history')}</div>
              <div class="runs card-s" style="overflow: hidden">{#each history as r (r.id)}{@render runRow(r, false)}{/each}{#if !history.length && !unread.runs}<div class="muted sm" style="padding: 12px 14px">{t('rt.never')}</div>{/if}</div>
            {/if}
          </div>
        {/if}
      </div>
    {:else}
      <div class="runs card-s" style="overflow: hidden; max-width: 1100px">
        {#each data.runs as r (r.id)}{@render runRow(r, true)}{/each}
        {#if !data.runs.length && !unread.runs}<div class="empty"><span class="ic"><Icon name="play" size="l" /></span><b>{t('rt.noRuns')}</b><span>{t('rt.noRunsHint')}</span></div>{/if}
      </div>
    {/if}
  </div>
</main>

<style>
  fieldset.frm { border: 0; margin: 0; padding: 0; min-width: 0; }
  .draft-notice { display: flex; align-items: center; gap: 10px; flex-wrap: wrap; margin-bottom: 14px; padding: 10px; background: var(--bg-3); border: 1px solid var(--line-2); border-radius: var(--r-2); font-size: 12px; }
  .draft-notice > span { display: flex; flex-direction: column; gap: 4px; flex: 1 1 200px; }
  .draft-notice b { color: var(--warn); }
  .editor-error { display: flex; align-items: center; gap: 10px; flex-wrap: wrap; padding-bottom: 14px; color: var(--bad); font-size: 13px; }
  .editor-error > span { flex: 1 1 240px; overflow-wrap: anywhere; }
  .draft-notice.proposal b { color: var(--accent); }
  .retry-at { color: var(--warn); }
  .hint.retired { color: var(--warn); overflow-wrap: anywhere; }
  /* names of channels are the owner's own words of any length */
  .rt-where .hint { overflow-wrap: anywhere; min-width: 0; }
  /* what the schedule being typed will do: a schedule of long lists has no spaces to wrap at */
  .cron-note { overflow-wrap: anywhere; min-width: 0; }
  .cron-note.bad { color: var(--bad); }
  .cron-note.warn { color: var(--warn); }
  /* the line over the routines — the bots' own jobs are in their "Work"; a bot's name is the way there */
  .bot-jobs { margin: 0 0 4px; overflow-wrap: anywhere; }
  /* the signing of the webhook: whether it signs, the key shown once with its copy, how to sign */
  .sig .hint.ok { color: var(--ok); } .sig .hint.bad { color: var(--bad); }
  .sig-key { display: flex; align-items: center; gap: 6px 8px; flex-wrap: wrap; padding: 6px 8px; border: 1px solid var(--warn); border-radius: var(--r-1); background: var(--warn-soft); font-size: 12px; min-width: 0; }
  .sig-key > span { flex: 1 1 100%; min-width: 0; overflow-wrap: anywhere; }
  .sig-key code { flex: 1 1 200px; min-width: 0; font-family: var(--mono); font-size: 12px; overflow-wrap: anywhere; user-select: all; }
  .sig-how { overflow-wrap: anywhere; min-width: 0; }
  .sig-how code { font-family: var(--mono); font-size: 12px; overflow-wrap: anywhere; }
  /* "Manage skills" under the role's skills: a link to "Settings → Skills" */
  .skills-manage { display: block; height: auto; min-height: 0; margin-top: 4px; padding: 0; border: 0; background: transparent; color: var(--fg-2); font-size: 12px; text-decoration: underline dotted rgb(var(--accent-rgb) / .7); text-underline-offset: 3px; cursor: pointer; }
  .skills-manage:hover { color: var(--accent); }
  .bot-jobs .lnk { display: inline; height: auto; min-height: 0; padding: 0; border: 0; background: transparent; color: var(--fg-1); font: inherit; text-decoration: underline dotted rgb(var(--accent-rgb) / .7); text-underline-offset: 3px; cursor: pointer; }
  .bot-jobs .lnk:hover { color: var(--accent); }
  .rt-top .seg { min-width: 0; overflow-x: auto; }
  .rt-top .seg button { flex: 0 0 auto; white-space: nowrap; }
  @media (pointer: coarse) { .routines-main button:not(.switch), .routines-main input:not([type="radio"]):not([type="checkbox"]), .routines-main select { min-height: 44px; } .routines-main .radios label, .routines-main label.row { min-height: 44px; } }
  /* inside the section of bots, a phone: the section's switch and "+" on the first row, the two tabs of the place on the
     second — the switch stands where it stands in the place "Bots" */
  @media (max-width: 599px) { .rt-top.in-bots { flex-wrap: wrap; height: auto; padding-block: 6px; row-gap: 6px; } .rt-top.in-bots > .seg { order: 3; flex: 1 1 100%; } .rt-top.in-bots > .seg button { flex: 1 1 0; } }
  @media (max-width: 599px) { .rt-top { gap: 6px; } .rt-top .seg { flex: 1; } .rt-top > .sp { display: none; } .rt-top > button.primary { min-width: 44px; } .rt-item .st { max-width: 120px; overflow: hidden; text-overflow: ellipsis; } .draft-notice > span { flex-basis: 100%; } }
</style>
