<script lang="ts">
  // "Settings → MCP servers": one list of servers for the installation — own ones, the platform's, the installation's
  // switch of signing in under its own name —, the page of a server (its sign-in or its health, the connection or the
  // launch edited in place with saved values never shown, the engines, the workspaces), the window "Add an MCP server"
  // (the catalog, "Own server" with a paste read by the service), the installation's sign-in window (a link, the address
  // pasted back) and the engine's own sign-in in a terminal of a workspace (`sign == "engine"`). Every change says what
  // was done and that it holds in new conversations.
  import { onMount, untrack } from 'svelte';
  import { ui, data, engineTitle } from '../state.svelte';
  import { api, agents } from '../api';
  import { t, tn, fmt } from '../i18n';
  import { toast, toasts } from '../toast.svelte';
  import { menu } from '../menu.svelte';
  import Icon from '../Icon.svelte';
  import Term from '../Term.svelte';
  import MsWindow from '../ui/MsWindow.svelte';
  import { SettingsPage } from '../settingsPage.svelte';
  import { MCP_CATALOG, CATALOG_CATS, catalogFor, type CatalogEntry, type CatalogCat } from '../mcpCatalog';
  import { mcpReg, MCP_ENGINES, secretRow, splitArgs, joinArgs, detailOf, tileOf, worstHealth, type McpServersAnswer, type McpServerRec, type McpPlatformRec, type McpServerBody, type McpParsed, type McpKind, type McpSecretRow, type McpCheck, type McpHealthOne } from '../mcpServers';
  import '../mcpskills.css';

  const CALLBACK = 'http://localhost:33418/callback';
  const ENG_ROWS = [...MCP_ENGINES, 'antigravity'] as const;
  type KvRow = { name: string; value: string; saved: boolean; show: boolean };
  type Status = { text: string; tone: 'warn' | 'bad' | 'quiet'; act?: 'sign'; replaces?: boolean; health?: McpHealthOne['status']; title?: string };

  let ans = $state<McpServersAnswer | null>(null);
  let loading = $state(false); let loadErr = $state('');
  let loadSeq = 0;
  async function load() {
    const seq = ++loadSeq; loading = true; loadErr = '';
    try {
      const r = await mcpReg.list(); if (seq !== loadSeq) return;
      // (a server changed by this page while the list was being read keeps the answer of that change: it is the newer one)
      const mine = new Map((ans?.servers ?? []).map((x) => [x.id, x]));
      ans = { ...r, servers: r.servers.map((x) => { const m = mine.get(x.id); return m && m.updated_at > x.updated_at ? m : x; }) }; void loadPolicy();
    }
    catch (e) { if (seq === loadSeq) loadErr = msg(e); }
    finally { if (seq === loadSeq) loading = false; }
  }
  const msg = (e: unknown) => (e instanceof Error ? e.message : String(e));
  const page = new SettingsPage('mcp');
  // the marks of the catalog's services (mcpBrands.ts): local files of the app, loaded on demand; a tile shows its two
  // letters until they are there, and when a service has no mark
  let marks = $state<Record<string, string>>({});
  const markOf = (s: { catalog?: string | null; url?: string }) => { const c = catalogFor(s); return c ? marks[c.id] : undefined; };
  onMount(() => { ui.mcpWs = null; void import('../mcpBrands').then((m) => { marks = m.BRAND_MARKS; }).catch(() => {}); return page.mount(); });
  // the list is read again each time the list or the page of a server is opened: the service may have changed it meanwhile
  // (a workspace made since, a server imported from one)
  $effect(() => { void page.id; untrack(() => void load()); });

  const brand = $derived(ans?.brand.name?.trim() || 'AgentVerse OS');
  const brandOn = $derived(ans?.brand.on !== false);
  const own = $derived(ans?.servers ?? []);
  const allWs = $derived(ans?.workspaces.map((w) => w.name) ?? []);
  const titleOf = (s: { title?: string; name: string }) => s.title?.trim() || s.name;
  const isBrand = (s: McpServerRec) => s.sign === 'brand' && s.kind !== 'stdio';
  const running = (w: string) => !!ans?.workspaces.find((x) => x.name === w)?.running;
  /** The workspaces of a server's page: the installation's, and any its answer names that the list did not (made since) */
  const wsOf = (s: { workspaces: { on: string[] } }) => [...allWs, ...s.workspaces.on.filter((w) => !allWs.includes(w))];
  /** A workspace the list knows is stopped by its word; one it does not know yet — by what was applied there */
  const stopped = (s: McpServerRec, w: string) => (allWs.includes(w) ? !running(w) : s.state.apply?.[w]?.state === 'stopped');
  function upsert(s: McpServerRec) { if (!ans) return; const i = ans.servers.findIndex((x) => x.id === s.id); ans = { ...ans, servers: i < 0 ? [...ans.servers, s] : ans.servers.map((x) => (x.id === s.id ? s : x)) }; }

  // ---- one message after a change: what was done, and that it holds in new conversations (a conversation that runs keeps
  // the list it started with). A new message takes the place of the one before it.
  let saidId = 0;
  function said(what: string, quiet = false, kind: 'ok' | 'bad' = 'ok') { if (saidId) toasts.drop(saidId); saidId = toast(quiet ? what : `${what}. ${t('msv.newConvs')}`, kind); }

  // ---- words of a row
  function engWords(off: string[]) { const on = MCP_ENGINES.filter((e) => !off.includes(e)).length; return on === MCP_ENGINES.length ? t('msv.allEngines') : !on ? t('msv.noEngines') : t('msv.someEngines', { n: on, all: MCP_ENGINES.length }); }
  function wsWords(later: boolean, onList: string[], cap = false) {
    const all = [...allWs, ...onList.filter((w) => !allWs.includes(w))];
    const on = all.filter((w) => onList.includes(w)), off = all.filter((w) => !onList.includes(w));
    const txt = !on.length ? (later ? t('msv.wsOnlyNew') : t('msv.wsNone')) : !off.length && later ? t('msv.wsAll') : later ? t('msv.wsExcept', { list: off.join(', ') }) : t('msv.wsOnly', { list: on.join(', ') });
    return cap ? txt.charAt(0).toUpperCase() + txt.slice(1) : txt;
  }
  const summary = (s: McpServerRec) => { const w = wsWords(s.workspaces.later, s.workspaces.on); return engWords(s.engines_off) + (w === t('msv.wsAll') ? '' : ` · ${w}`); };
  const healthWord = (h: McpHealthOne) => (h.status === 'ok' ? t('mcph.ok') : h.status === 'auth' ? t('mcph.auth') : h.status === 'fail' ? t('mcph.fail') : h.detail || '—');
  /** What stands in the way of a server, in words: what the owner must do — a button of the row; a failure takes the
   *  address's place. Nothing when all is well. */
  function rowStatus(s: McpServerRec): Status | null {
    if (isBrand(s) && brandOn && (s.state.connection === 'needs_login' || s.state.connection === 'not_registered')) return { text: t('msv.needLogin'), tone: 'warn', act: 'sign' };
    const failed = Object.entries(s.state.apply ?? {}).filter(([w, a]) => a.state === 'failed' && s.workspaces.on.includes(w));
    if (failed.length) return { text: t('msv.notApplied', { ws: failed.map(([w]) => w).join(', ') }), tone: 'bad', replaces: true, title: failed.map(([w, a]) => `${w}: ${a.error ?? ''}`).join('\n') };
    const h = worstHealth(s.state.health, s.workspaces.on);
    if (h?.status === 'fail') return { text: `${t('mcph.fail')} · ${h.ws.join(', ')}`, tone: 'bad', replaces: true, health: 'fail', title: h.detail };
    if (h?.status === 'auth') return { text: `${t('mcph.auth')} · ${h.ws.join(', ')}`, tone: 'warn', health: 'auth', title: h.detail };
    return null;
  }
  const agoWords = (at: number) => { const a = fmt.ago(at); return a === t('time.now') ? a : t('msv.ago', { ago: a }); };
  const lastCheck = $derived(own.reduce((m, s) => Math.max(m, s.state.health?.at ?? 0), 0));

  // ---- the installation's switch, the check of every server
  let masterBusy = $state(false);
  async function setMaster() {
    if (masterBusy || !ans) return; masterBusy = true; const on = !brandOn;
    try { await agents.saveSettings({ mcp_brand: on }); await load(); said(on ? t('msv.masterOn') : t('msv.masterOff')); }
    catch (e) { said(msg(e), true, 'bad'); } finally { masterBusy = false; }
  }
  let checkingAll = $state(false); let checking = $state<Record<string, boolean>>({});
  function putHealth(id: string, h: McpCheck) { const s = own.find((x) => x.id === id); if (s) upsert({ ...s, state: { ...s.state, health: h } }); }
  async function checkAll() {
    if (checkingAll) return; checkingAll = true;
    try {
      const r = await mcpReg.checkAll(); for (const [id, h] of Object.entries(r.servers)) putHealth(id, h);
      const n = Object.keys(r.servers).length; const bad = own.filter((s) => r.servers[s.id] && rowStatus(s)).length;
      said(tn('msv.checkedN', n) + (bad ? t('msv.withRemarks', { n: bad }) : ''), true);
    } catch (e) { said(msg(e), true, 'bad'); } finally { checkingAll = false; }
  }
  async function checkOne(s: McpServerRec) {
    if (checking[s.id]) return; checking = { ...checking, [s.id]: true };
    try { const h = await mcpReg.check(s.id); putHealth(s.id, h); const w = worstHealth(h, s.workspaces.on); said(w && w.status !== 'ok' ? `${titleOf(s)}: ${healthWord({ status: w.status, detail: '' })} · ${w.ws.join(', ')}` : t('msv.checkedOne', { title: titleOf(s) }), true); }
    catch (e) { said(msg(e), true, 'bad'); } finally { const { [s.id]: _done, ...rest } = checking; checking = rest; }
  }

  // ---- the native connector of Claude Code to the same service (a catalog entry names it): a rule of the managed policy of
  // every workspace, added or taken out one at a time (the core keeps every other rule and the bypass switch)
  let policyDeny = $state<string[] | null>(null); let connectorBusy = $state(false);
  async function loadPolicy() { if (policyDeny !== null || !own.some((s) => catalogFor(s)?.connector)) return; try { const r = await api.agentsPolicyGet(); policyDeny = r.deny ?? []; } catch {} }
  async function connectorRule(name: string, rule: string, deny: boolean) {
    if (connectorBusy) return; connectorBusy = true;
    try { const r = await api.agentsPolicyPut(deny ? { deny_add: [rule] } : { deny_remove: [rule] }); policyDeny = r.deny ?? []; said(t(deny ? 'msv.connectorOff' : 'msv.connectorOn', { name })); }
    catch (e) { said(msg(e), true, 'bad'); } finally { connectorBusy = false; }
  }

  // ---- the page of a server
  const cur = $derived(page.id ? own.find((s) => s.id === page.id) ?? null : null);
  const curPlatform = $derived(page.id && !cur ? ans?.platform.find((p) => p.id === page.id) ?? null : null);
  let busy = $state(false);
  /** One change of a server: the page then shows the server exactly as the answer returned it. `what` — the words of the
   *  message, from that answer when they tell where the server is on. */
  async function change(s: McpServerRec, body: McpServerBody, what: string | ((r: McpServerRec) => string), quiet = false): Promise<McpServerRec | null> {
    if (busy) return null; busy = true;
    try { const r = await mcpReg.update(s.id, body); upsert(r); said(typeof what === 'function' ? what(r) : what, quiet); return r; }
    catch (e) { said(msg(e), true, 'bad'); return null; } finally { busy = false; }
  }
  function toggleEngine(s: McpServerRec, e: string) {
    const off = s.engines_off.includes(e); const next = off ? s.engines_off.filter((x) => x !== e) : [...s.engines_off, e];
    void change(s, { engines_off: next }, t(off ? 'msv.engOn' : 'msv.engOff', { title: titleOf(s), engine: engineTitle(e) }));
  }
  function allEngines(s: McpServerRec) {
    const allOff = MCP_ENGINES.every((e) => s.engines_off.includes(e));
    void change(s, { engines_off: allOff ? [] : [...MCP_ENGINES] }, t(allOff ? 'msv.engAllOn' : 'msv.engAllOff', { title: titleOf(s) }));
  }
  // where a server is on: only the change goes — the workspace ticked or unticked, or "New workspaces" — so that a
  // workspace the service added meanwhile is not undone; a refused change puts the box back as it was
  const whereWords = (r: McpServerRec) => `${titleOf(r)}: ${wsWords(r.workspaces.later, r.workspaces.on)}`;
  async function toggleWs(s: McpServerRec, w: string, box: HTMLInputElement) {
    const on = box.checked;
    if (!(await change(s, { workspaces: on ? { add: [w] } : { remove: [w] } }, whereWords))) box.checked = !on;
  }
  async function toggleLater(s: McpServerRec, box: HTMLInputElement) {
    const later = box.checked;
    if (!(await change(s, { workspaces: { later } }, whereWords))) box.checked = !later;
  }
  async function setSign(s: McpServerRec, sign: 'brand' | 'engine' | 'none') {
    if (s.sign === sign) return;
    const r = await change(s, { sign }, t(sign === 'brand' ? 'msv.signSaidBrand' : sign === 'engine' ? 'msv.signSaidEngine' : 'msv.signSaidNone', { title: titleOf(s), brand }));
    if (r && needsSign(r)) openSign(r);
  }
  const needsSign = (s: McpServerRec) => isBrand(s) && brandOn && (s.state.connection === 'needs_login' || s.state.connection === 'not_registered');
  function signMenu(el: HTMLElement, s: McpServerRec) {
    menu.show(el, [{ icon: 'refresh', label: t('msv.signAgain'), on: () => openSign(s) }, { sep: true }, { icon: 'x', label: t('msv.signOut'), danger: true, on: () => void signOut(s) }]);
  }
  async function signOut(s: McpServerRec) {
    try { await agents.mcpSignOut(s.url); await load(); said(t('msv.signedOut', { title: titleOf(s) }), true); } catch (e) { said(msg(e), true, 'bad'); }
  }

  // editing in place: the fields of the connection or the launch; saved values are never shown — a row keeps (empty), replaces
  // (typed) or deletes (taken out) what is saved
  let draft = $state<{ id: string; at: number; name: string; url: string; command: string; args: string; headers: KvRow[]; env: KvRow[] } | null>(null);
  const rowsOf = (l: { name: string; saved: boolean }[]): KvRow[] => l.map((r) => ({ name: r.name, value: '', saved: r.saved, show: false }));
  const baseOf = (s: McpServerRec) => ({ id: s.id, at: s.updated_at, name: s.name, url: s.url, command: s.command, args: joinArgs(s.args), headers: rowsOf(s.headers), env: rowsOf(s.env) });
  $effect(() => { const s = cur; untrack(() => { if (!s) { draft = null; return; } if (!draft || draft.id !== s.id || (draft.at !== s.updated_at && !dirty)) draft = baseOf(s); }); });
  const rowsSig = (rows: KvRow[]) => JSON.stringify(rows.map((r) => [r.name.trim(), r.value]));
  const dirty = $derived.by(() => {
    if (!draft || !cur || draft.id !== cur.id) return false; const b = baseOf(cur);
    return draft.name !== b.name || draft.url !== b.url || draft.command !== b.command || draft.args !== b.args || rowsSig(draft.headers) !== rowsSig(b.headers) || rowsSig(draft.env) !== rowsSig(b.env);
  });
  const reqRows = (rows: KvRow[]): McpSecretRow[] => rows.filter((r) => r.name.trim()).map((r) => (r.value ? { name: r.name.trim(), value: r.value } : { name: r.name.trim() }));
  async function saveDraft() {
    const s = cur, d = draft; if (!s || !d || !dirty) return; const b = baseOf(s); const body: McpServerBody = {};
    if (d.name.trim() !== b.name) body.name = d.name.trim();
    if (s.kind === 'stdio') { if (d.command !== b.command) body.command = d.command.trim(); if (d.args !== b.args) body.args = splitArgs(d.args); if (rowsSig(d.env) !== rowsSig(b.env)) body.env = reqRows(d.env); }
    else { if (d.url !== b.url) body.url = d.url.trim(); if (rowsSig(d.headers) !== rowsSig(b.headers)) body.headers = reqRows(d.headers); }
    const r = await change(s, body, t('msv.saved', { title: titleOf(s) }));
    if (r) draft = baseOf(r);
  }
  function eye(r: KvRow) { if (!r.value && r.saved) { toast(t('msv.kvSavedHidden'), 'info'); return; } r.show = !r.show; }

  // ---- windows
  type Win = { kind: 'add' } | { kind: 'custom' } | { kind: 'sign'; id: string } | { kind: 'remove'; id: string } | { kind: 'engine'; id: string };
  let win = $state<Win | null>(null);
  const winId = $derived(win && 'id' in win ? win.id : null);
  const winServer = $derived(winId ? own.find((s) => s.id === winId) ?? null : null);

  // removal
  async function remove(s: McpServerRec) {
    if (busy) return; busy = true;
    try { await mcpReg.remove(s.id); win = null; if (ans) ans = { ...ans, servers: ans.servers.filter((x) => x.id !== s.id) }; if (page.id === s.id) page.back(); said(t('msv.removed', { title: titleOf(s) })); }
    catch (e) { said(msg(e), true, 'bad'); } finally { busy = false; }
  }

  // the catalog
  let q = $state(''); let cat = $state<'all' | CatalogCat>('all');
  const catName = (c: string) => t(c === 'all' ? 'msv.catAll' : c === 'code' ? 'msv.catCode' : c === 'watch' ? 'msv.catWatch' : c === 'docs' ? 'msv.catDocs' : 'msv.catMore');
  const entryTitle = (c: CatalogEntry) => (c.titleKey ? t(c.titleKey) : c.title);
  const catRows = $derived.by(() => { const s = q.trim().toLowerCase(); return MCP_CATALOG.filter((c) => (cat === 'all' || c.cat === cat) && (!s || `${entryTitle(c)} ${c.title} ${t(`mcc.${c.id}`)}`.toLowerCase().includes(s))); });
  const added = (c: CatalogEntry) => own.find((s) => catalogFor(s)?.id === c.id) ?? null;
  let picking = $state('');
  async function pick(c: CatalogEntry) {
    if (picking) return;
    if (c.sign === 'key') { openCustom({ name: c.id, kind: 'http', url: c.url, command: '', args: [], headers: [c.header ?? 'Authorization'], env: [], taken: false }, { title: entryTitle(c), catalog: c.id, paste: c.url, keyed: true }); return; }
    picking = c.id;
    try {
      const r = await mcpReg.create({ name: c.id, title: entryTitle(c), kind: 'http', url: c.url, catalog: c.id, ...(c.sign === 'none' ? { sign: 'none' as const } : {}) });
      upsert(r); win = null; void loadPolicy();
      if (needsSign(r)) openSign(r); else { said(t('msv.addedOne', { title: titleOf(r) })); if (r.sign_note) page.open(r.id); }
    } catch (e) { said(msg(e), true, 'bad'); } finally { picking = ''; }
  }
  function manage(s: McpServerRec) { win = null; page.open(s.id); }

  // "Own server": what is pasted is read by the service (an address, a command, a block of `mcpServers`, lines of `mcp add`);
  // one server opens as a form, several — as a list to tick
  let paste = $state(''); let parsed = $state<McpParsed[] | null>(null); let parseErr = $state(''); let parsing = $state(false); let parseSeq = 0; let parseT: ReturnType<typeof setTimeout> | undefined;
  let pickMap = $state<Record<number, boolean>>({});
  let one = $state<{ name: string; kind: McpKind; url: string; command: string; args: string; headers: KvRow[]; env: KvRow[]; brand: boolean; title: string; catalog: string | null; taken: string } | null>(null);
  let addErr = $state(''); let adding = $state(false);
  function rowsFrom(l: (string | McpSecretRow)[]): KvRow[] { return l.map((r) => { const x = secretRow(r); return { name: x.name, value: x.value ?? '', saved: false, show: false }; }); }
  /** `keyed` — a server of the catalog that takes a key in a header: it is not asked for the installation's sign-in */
  type OneExtra = { title?: string; catalog?: string | null; paste?: string; keyed?: boolean };
  function toOne(p: McpParsed, extra: OneExtra = {}) {
    const headers = rowsFrom(p.headers), env = rowsFrom(p.env);
    one = { name: p.name, kind: p.kind, url: p.url, command: p.command, args: joinArgs(p.args), headers, env, brand: brandOn && !extra.keyed && !headers.some((h) => h.value), title: extra.title ?? '', catalog: extra.catalog ?? null, taken: p.taken ? p.name : '' };
  }
  function openCustom(p?: McpParsed, extra: OneExtra = {}) {
    clearTimeout(parseT); parseSeq++; parsing = false; parseErr = ''; addErr = ''; pickMap = {};
    if (p) { paste = extra.paste ?? ''; parsed = [p]; toOne(p, extra); } else { paste = ''; parsed = null; one = null; }
    win = { kind: 'custom' };
  }
  function onPaste() {
    clearTimeout(parseT); addErr = ''; const text = paste.trim();
    if (!text) { parseSeq++; parsed = null; one = null; parseErr = ''; parsing = false; return; }
    parseT = setTimeout(async () => {
      const seq = ++parseSeq; parsing = true;
      try { const r = await mcpReg.parse(text); if (seq !== parseSeq) return; parseErr = ''; parsed = r.servers; pickMap = {}; if (r.servers.length === 1) toOne(r.servers[0]); else one = null; }
      catch (e) { if (seq !== parseSeq) return; parsed = null; one = null; parseErr = msg(e); }
      finally { if (seq === parseSeq) parsing = false; }
    }, 300);
  }
  const ownNames = $derived(new Set(own.map((s) => s.name)));
  const oneTaken = $derived(!!one && (ownNames.has(one.name.trim()) || (!!one.taken && one.name.trim() === one.taken)));
  const picked = $derived(parsed && parsed.length > 1 ? parsed.filter((p, i) => !p.taken && !ownNames.has(p.name) && pickMap[i] !== false) : []);
  const canAdd = $derived(!adding && !parsing && !parseErr && (parsed && parsed.length > 1 ? picked.length > 0 : !!one && !!one.name.trim() && !oneTaken && (one.kind === 'stdio' ? !!one.command.trim() : !!one.url.trim())));
  const addLabel = $derived(adding ? t('msv.adding') : parsed && parsed.length > 1 && picked.length > 1 ? tn('msv.addN', picked.length) : t('msv.add'));
  /** How a pasted http server is signed in: asked as the installation first when the box is on (the service falls back to
   *  the engine's own sign-in and says why); a server that carries a key needs none. */
  const signFor = (kind: McpKind, brandBox: boolean, keyed: boolean): Pick<McpServerBody, 'sign'> => (kind === 'stdio' ? {} : brandBox && brandOn ? {} : { sign: keyed ? 'none' : 'engine' });
  function bodyOfOne(): McpServerBody {
    const o = one!; const rows = (l: KvRow[]) => l.filter((r) => r.name.trim() && r.value).map((r) => ({ name: r.name.trim(), value: r.value }));
    const headers = rows(o.headers), env = rows(o.env);
    return { name: o.name.trim(), ...(o.title ? { title: o.title } : {}), kind: o.kind, ...(o.kind === 'stdio' ? { command: o.command.trim(), args: splitArgs(o.args), env } : { url: o.url.trim(), headers }), ...(o.catalog ? { catalog: o.catalog } : {}), ...signFor(o.kind, o.brand, headers.length > 0) };
  }
  function bodyOfParsed(p: McpParsed): McpServerBody {
    const rows = (l: (string | McpSecretRow)[]) => l.map(secretRow).filter((r): r is { name: string; value: string } => !!r.value);
    const headers = rows(p.headers), env = rows(p.env);
    return { name: p.name, kind: p.kind, ...(p.kind === 'stdio' ? { command: p.command, args: p.args, env } : { url: p.url, headers }), ...signFor(p.kind, true, headers.length > 0) };
  }
  async function addCustom() {
    if (!canAdd) return; adding = true; addErr = '';
    const bodies = parsed && parsed.length > 1 ? picked.map(bodyOfParsed) : [bodyOfOne()];
    const done: McpServerRec[] = [];
    try { for (const b of bodies) { const r = await mcpReg.create(b); upsert(r); done.push(r); } }
    catch (e) { addErr = msg(e); }
    finally { adding = false; }
    if (!done.length) return;
    if (addErr) { said(done.length > 1 ? tn('msv.addedSrv', done.length) : t('msv.addedOne', { title: titleOf(done[0]) })); parsed = parsed?.filter((p) => !done.some((d) => d.name === p.name)) ?? null; return; }
    paste = ''; parsed = null; one = null; win = null; void loadPolicy();
    if (done.length === 1 && needsSign(done[0])) { openSign(done[0]); return; }
    said(done.length > 1 ? tn('msv.addedSrv', done.length) : t('msv.addedOne', { title: titleOf(done[0]) }));
    if (done.length === 1 && done[0].sign_note) page.open(done[0].id);
  }

  // the installation's sign-in: a link with PKCE from the service, the address the browser was sent back to pasted here
  let sign = $state<{ url: string; link: string; pasted: string; phase: 'starting' | 'link' | 'finishing'; error: string } | null>(null);
  function openSign(s: McpServerRec) {
    const url = s.url; sign = { url, link: '', pasted: '', phase: 'starting', error: '' }; win = { kind: 'sign', id: s.id };
    agents.mcpSignIn(url).then((r) => { if (sign?.url === url) sign = { ...sign, link: r.authorize_url, phase: 'link' }; }).catch((e) => { if (sign?.url === url) sign = { ...sign, error: msg(e) }; });
  }
  function cancelSign() { const s = sign; sign = null; win = null; if (s) void agents.mcpSignInCancel(s.url).catch(() => {}); }
  async function finishSign(s: McpServerRec) {
    const a = sign; if (!a || a.phase === 'finishing') return; const v = a.pasted.trim();
    if (!v) { sign = { ...a, error: t('msv.signEmpty') }; return; }
    if (!/^http:\/\/(localhost|127\.0\.0\.1):33418\/callback\?/.test(v)) { sign = { ...a, error: t('msv.signWrong', { url: `${CALLBACK}?` }) }; return; }
    if (!a.link) return;
    sign = { ...a, phase: 'finishing', error: '' };
    try { await agents.mcpSignInFinish(a.url, v); sign = null; win = null; await load(); said(t('msv.signDone', { title: titleOf(s) }), true); }
    catch (e) { if (sign?.url === a.url) sign = { ...sign, phase: 'link', error: msg(e) }; }
  }
  async function copyLink() { try { await navigator.clipboard.writeText(sign?.link ?? ''); toast(t('set.loginCopied'), 'info'); } catch {} }

  // the engine's own sign-in (`sign == "engine"`): `claude mcp login <name> --no-browser` / `codex mcp login <name>` in a
  // terminal of a running workspace the server is on; the address after the sign-in goes into the same terminal
  let eng = $state<{ ws: string; engine: 'claude' | 'codex'; pty: string | null; paste: string; done: boolean; code: number | null; error: string } | null>(null);
  const engWsOf = (s: McpServerRec) => (ans?.workspaces ?? []).filter((w) => w.running && s.workspaces.on.includes(w.name)).map((w) => w.name);
  function openEngine(s: McpServerRec, engine: 'claude' | 'codex') { win = { kind: 'engine', id: s.id }; const ws = engWsOf(s)[0] ?? ''; eng = { ws, engine, pty: null, paste: '', done: false, code: null, error: '' }; if (ws) void startEngine(s, ws, engine); }
  async function startEngine(s: McpServerRec, ws: string, engine: 'claude' | 'codex', logout = false) {
    const prev = eng; if (prev?.pty && !prev.done) { try { await api.ptyKill(prev.ws, prev.pty); } catch {} }
    eng = { ws, engine, pty: null, paste: '', done: false, code: null, error: '' };
    // through a login shell: the CLIs live in ~/.npm-global/bin, which is not in the daemon's PATH; the server's name is the
    // service's (latin letters, digits, - _ .) and is cut to them once more here
    const safe = s.name.replace(/[^A-Za-z0-9_.-]/g, '');
    const cmd = ['bash', '-lic', engine === 'codex' ? `codex mcp ${logout ? 'logout' : 'login'} ${safe}` : `claude mcp ${logout ? 'logout' : 'login'} ${safe}${logout ? '' : ' --no-browser'}`];
    try { const p = await api.ptyCreate(ws, { cmd, title: `MCP · ${logout ? 'logout' : 'login'} ${s.name}` }); if (eng && eng.ws === ws) eng = { ...eng, pty: p.id }; }
    catch (e) { if (eng) eng = { ...eng, error: msg(e) }; }
  }
  async function engPaste() { const a = eng; if (!a?.pty || !a.paste.trim()) return; try { await api.ptyInput(a.ws, a.pty, a.paste.trim() + '\r'); eng = { ...a, paste: '' }; } catch (e) { eng = { ...a, error: msg(e) }; } }
  async function closeEngine() { const a = eng, s = winServer; eng = null; win = null; if (a?.pty && !a.done) { try { await api.ptyKill(a.ws, a.pty); } catch {} } if (a?.done && s) void checkOne(s); }

  function closeWin() { if (win?.kind === 'sign') cancelSign(); else if (win?.kind === 'engine') void closeEngine(); else win = null; }
  const engNote = (e: string, s: McpServerRec): [string, string] | null => {
    if (e === 'antigravity') return [t('msv.engNoMcp'), 'quiet'];
    if (e === 'codex' && s.kind !== 'stdio' && s.headers.length) return [t('msv.engNoHeaders'), 'warn'];
    if ((e === 'codex' || e === 'dsh') && s.kind === 'sse') return [t('msv.engNoSse'), 'warn'];
    if (s.sign === 'engine' && (e === 'claude' || e === 'codex') && worstHealth(s.state.health, s.workspaces.on)?.status === 'auth') return [t('msv.engNeedLogin'), 'warn'];
    return null;
  };
  /** A workspace's own line on the page of a server: stopped, not applied, being applied, or what the check said there. */
  function wsLine(s: McpServerRec, w: string): Status | null {
    if (stopped(s, w) || s.state.apply?.[w]?.state === 'stopped') return null;
    if (!s.workspaces.on.includes(w)) return null;
    const a = s.state.apply?.[w];
    if (a?.state === 'failed') return { text: t('msv.applyFailed', { error: a.error ?? '' }), tone: 'bad' };
    if (a?.state === 'pending') return { text: t('msv.applyPending'), tone: 'quiet' };
    const h = s.state.health?.workspaces[w];
    if (!h) return null;
    return { text: healthWord(h), tone: h.status === 'fail' ? 'bad' : h.status === 'auth' ? 'warn' : 'quiet', health: h.status, title: h.detail };
  }
  const tileText = (s: { kind?: McpKind; title?: string; name: string; catalog?: string | null; url?: string }) => catalogFor(s)?.tile ?? (s.kind === 'stdio' ? '' : tileOf(titleOf(s)));
</script>

{#snippet tile(s: { kind?: McpKind; title?: string; name: string; catalog?: string | null; url?: string }, size = '', platform = false)}
  {@const mark = platform ? undefined : markOf(s)}
  {@const tx = platform || mark ? '' : tileText(s)}
  <span class="ms-logo {size}" class:brand={!!mark} aria-hidden="true">{#if mark}<img class="ms-mark" src={mark} alt="" draggable="false" />{:else if tx}{tx}{:else}<Icon name={platform ? 'globe' : 'terminal'} size="s" />{/if}</span>
{/snippet}

{#snippet group(title: string, body: import('svelte').Snippet, right?: import('svelte').Snippet, sub = '')}
  <section class="ms-g"><div class="ms-gh"><div><h3>{title}</h3>{#if sub}<small>{sub}</small>{/if}</div>{#if right}{@render right()}{/if}</div>{@render body()}</section>
{/snippet}

{#snippet kv(rows: KvRow[], what: 'header' | 'var', ro: boolean, onchange: () => void)}
  <div class="ms-kv">
    {#each rows as r, i (i)}
      <div class="ms-kvr" data-kv={r.name}>
        <input class="mono" aria-label={t('msv.kvName')} placeholder={t('msv.kvName')} bind:value={r.name} disabled={ro || r.saved} oninput={onchange} />
        <input class="mono" type={r.show ? 'text' : 'password'} autocomplete="off" aria-label={t('msv.kvValue')} placeholder={r.saved ? t('msv.kvSaved') : t('msv.kvValue')} bind:value={r.value} disabled={ro} oninput={onchange} />
        <button type="button" class="icon ghost" aria-label={t('msv.kvShow')} disabled={ro} onclick={() => eye(r)}><Icon name={r.saved && !r.value ? 'lock' : r.show ? 'eyeOff' : 'eye'} size="s" /></button>
        {#if !ro}<button type="button" class="ghost ms-xs ms-kv-del" onclick={() => { rows.splice(i, 1); onchange(); }}>{t('msv.kvRemove')}</button>{/if}
      </div>
    {/each}
    {#if !ro}<button type="button" class="link ms-kv-add" onclick={() => { rows.push({ name: '', value: '', saved: false, show: false }); onchange(); }}>{what === 'header' ? t('msv.addHeader') : t('msv.addVar')}</button>{/if}
  </div>
{/snippet}

<div class="ms-page mcp-servers" data-ms-page={cur ? 'server' : curPlatform ? 'platform' : 'list'}>
  {#if loadErr}<div class="ms-err load-error" role="alert"><Icon name="alert" size="s" /><span style="flex: 1">{loadErr}</span><button class="sm" disabled={loading} onclick={load}>{t('sx.retry')}</button></div>{/if}
  {#if !ans && loading}<p class="muted sm" role="status">{t('common.loading')}</p>{/if}

  {#if ans && page.id && !cur && !curPlatform}
    <div class="ms-empty"><b>{t('msv.notFound')}</b><button onclick={() => page.back()}>{t('msv.toList')}</button></div>

  {:else if ans && curPlatform}
    {@const p = curPlatform}
    <header class="ms-head"><button class="icon ms-back" aria-label={t('msv.back')} title={t('msv.back')} onclick={() => page.back()}><Icon name="chevronLeft" /></button>{@render tile(p, 'l', true)}<div class="ms-tx"><h2>{titleOf(p)}</h2><span class="mono ms-addr">{p.command}</span></div></header>
    <div class="ms-card"><div class="in"><div class="ms-set"><div><b>{t('msv.platformTitle')}</b><small>{t('msv.platformText', { where: t('msv.whereBrowser') })}</small></div><button onclick={() => (ui.settingsTab = 'browser')}>{t('msv.platformOpen')}</button></div></div></div>
    {#snippet pLaunch()}<div class="ms-card ms-conn"><div class="in"><label class="ms-fl"><span>{t('msv.fName')}</span><input class="mono" value={p.name} disabled /></label><label class="ms-fl"><span>{t('msv.fCommand')}</span><input class="mono" value={p.command} disabled /></label></div></div>{/snippet}
    {@render group(t('msv.launch'), pLaunch)}
    {#snippet pEng()}<div class="ms-card ms-rows">{#each ENG_ROWS as e (e)}<div class="ms-er" data-engine={e}><span class="av {e}" aria-hidden="true"><Icon name={e} size="s" /></span><span class="ms-tx"><b>{engineTitle(e)}</b>{#if e === 'antigravity'}<span class="ms-l2"><span class="ms-st quiet">{t('msv.engNoMcp')}</span></span>{/if}</span><button class="switch" class:on={e !== 'antigravity'} role="switch" aria-checked={e !== 'antigravity'} aria-label={engineTitle(e)} data-e={e} disabled></button></div>{/each}</div>{/snippet}
    {@render group(t('msv.engines'), pEng, undefined, t('msv.enginesSub'))}
    {#snippet pWs()}<div class="ms-card ms-rows">{#each wsOf({ workspaces: { on: p.workspaces } }) as w (w)}<label class="ms-wr" data-ws-row={w}><input type="checkbox" data-ws={w} checked={p.workspaces.includes(w)} disabled /><Icon name="folder" size="s" /><span class="ms-tx"><b>{w}</b></span>{#if !running(w)}<span class="chip">{t('msv.stopped')}</span>{/if}</label>{/each}</div>{/snippet}
    {@render group(t('msv.workspaces'), pWs, undefined, wsWords(false, p.workspaces, true))}

  {:else if ans && cur && draft}
    {@const s = cur}
    {@const conn = catalogFor(s)?.connector}
    {@const h = worstHealth(s.state.health, s.workspaces.on)}
    <header class="ms-head"><button class="icon ms-back" aria-label={t('msv.back')} title={t('msv.back')} onclick={() => page.back()}><Icon name="chevronLeft" /></button>{@render tile(s, 'l')}<div class="ms-tx"><h2>{titleOf(s)}</h2><span class="mono ms-addr">{detailOf(s)}</span></div></header>
    <div class="ms-card ms-status" data-mcp={s.name}><div class="in">
      {#if isBrand(s)}
        {#if !brandOn}<div class="ms-set"><div><b>{t('msv.brandOff')}</b><small>{t('msv.brandOffText')}</small></div></div>
        {:else if s.state.connection === 'signed_in'}<div class="ms-set" data-brand-state="signed_in"><div><b>{t('msv.signedIn')}</b><small>{t('msv.signedInText', { brand })}</small></div><button class="icon ghost" aria-haspopup="menu" aria-label={t('msv.signActions')} onclick={(e) => signMenu(e.currentTarget, s)}><Icon name="more" /></button></div>
        {:else if s.state.connection === 'needs_login' || s.state.connection === 'not_registered'}<div class="ms-set" data-brand-state="needs_login"><div><b><span class="ms-st warn">{t('msv.needLogin')}</span></b><small>{t('msv.needLoginText')}</small></div><button class="ms-pill ms-sign" onclick={() => openSign(s)}>{t('msv.signIn')}</button></div>
        {:else}<div class="ms-set" data-brand-state="unknown"><div><b>{t('msv.signUnknown')}</b><small>{t('msv.signUnknownText')}</small></div></div>{/if}
      {/if}
      {#if s.sign_note}<div class="ms-set ms-sign-note" class:ms-note={isBrand(s)}><div><b><Icon name="alert" size="s" />{t('msv.signNoteTitle', { brand })}</b><small class="ms-foreign">{s.sign_note}</small></div></div>{/if}
      <div class="ms-set ms-health" class:ms-note={isBrand(s) || !!s.sign_note}>
        {#if h && h.status !== 'ok'}<div title={h.detail}><b><span class="ms-st mcp-health {h.status} {h.status === 'fail' ? 'bad' : h.status === 'auth' ? 'warn' : 'quiet'}">{healthWord({ status: h.status, detail: h.detail })} · {h.ws.join(', ')}</span></b><small>{t('msv.checkedBadText', { when: agoWords(s.state.health!.at) })}</small></div>
        {:else if h}<div><b>{t('msv.checkedOk')}</b><small>{t('msv.checkedOkText', { when: agoWords(s.state.health!.at).replace(/^./, (c) => c.toUpperCase()) })}</small></div>
        {:else}<div><b>{t('msv.never')}</b><small>{t('msv.neverText')}</small></div>{/if}
        <button class="ms-check-one" disabled={!!checking[s.id]} onclick={() => checkOne(s)}><Icon name="refresh" size="s" /> {checking[s.id] ? t('msv.checking') : t('msv.check')}</button>
      </div>
      {#if conn && policyDeny}
        {#if policyDeny.includes(conn.rule)}<div class="ms-set ms-note ok mcp-connector denied"><div><b><Icon name="check" size="s" />{t('msv.connectorDenied', { name: conn.name })}</b><small>{t('msv.connectorDeniedText')}</small></div><button class="ghost ms-xs mcp-connector-allow" disabled={connectorBusy} onclick={() => connectorRule(conn.name, conn.rule, false)}>{t('msv.connectorAllow')}</button></div>
        {:else}<div class="ms-set ms-note mcp-connector"><div><b><Icon name="alert" size="s" />{t('msv.connectorHas', { name: conn.name })}</b><small>{t('msv.connectorHasText')}</small></div><button class="mcp-connector-deny" disabled={connectorBusy} onclick={() => connectorRule(conn.name, conn.rule, true)}><Icon name="shield" size="s" /> {t('msv.connectorDeny')}</button></div>{/if}
      {/if}
    </div></div>

    {#snippet launch()}
      <div class="ms-card ms-conn" class:dirty><div class="in">
        <label class="ms-fl"><span>{t('msv.fName')}</span><input class="mono ms-f-name" bind:value={draft!.name} disabled={busy} autocomplete="off" /></label>
        {#if s.kind === 'stdio'}
          <label class="ms-fl"><span>{t('msv.fCommand')}</span><input class="mono ms-f-command" bind:value={draft!.command} disabled={busy} autocomplete="off" /></label>
          <label class="ms-fl"><span>{t('msv.fArgs')}</span><input class="mono ms-f-args" bind:value={draft!.args} disabled={busy} autocomplete="off" /></label>
          <div class="ms-fl"><span>{t('msv.fEnv')}</span>{@render kv(draft!.env, 'var', busy, () => {})}{#if draft!.env.some((r) => r.saved)}<small class="ms-kept">{t('msv.kept')}</small>{/if}</div>
        {:else}
          <label class="ms-fl"><span>{t('msv.fUrl')}</span><input class="mono ms-f-url" bind:value={draft!.url} disabled={busy} autocomplete="off" /></label>
          <div class="ms-fl"><span>{t('msv.fHeaders')}</span>{@render kv(draft!.headers, 'header', busy, () => {})}{#if draft!.headers.some((r) => r.saved)}<small class="ms-kept">{t('msv.kept')}</small>{/if}</div>
          <div class="ms-set ms-as"><div><b>{t('msv.sign')}</b><small>{s.sign === 'brand' ? t('msv.signBrandHint') : s.sign === 'engine' ? t('msv.signEngineHint') : t('msv.signNoneHint')}</small></div>
            <span class="seg" role="group" aria-label={t('msv.sign')}>{#each [['brand', t('msv.signBrand', { brand })], ['engine', t('msv.signEngine')], ['none', t('msv.signNone')]] as [k, l] (k)}<button type="button" class:active={s.sign === k} aria-pressed={s.sign === k} data-sign={k} disabled={busy} onclick={() => setSign(s, k as 'brand' | 'engine' | 'none')}>{l}</button>{/each}</span></div>
        {/if}
        {#if dirty}<div class="ms-save"><span class="muted">{t('msv.dirty')}</span><button disabled={busy} onclick={() => (draft = baseOf(s))}>{t('msv.cancel')}</button><button class="primary ms-save-do" disabled={busy || !draft!.name.trim()} onclick={saveDraft}>{busy ? t('msv.saving') : t('msv.save')}</button></div>{/if}
      </div></div>
    {/snippet}
    {@render group(s.kind === 'stdio' ? t('msv.launch') : t('msv.connection'), launch)}

    {#snippet engAll()}<button class="link ms-eng-all" disabled={busy} onclick={() => allEngines(s)}>{MCP_ENGINES.every((e) => s.engines_off.includes(e)) ? t('msv.allOn') : t('msv.allOff')}</button>{/snippet}
    {#snippet engines()}
      <div class="ms-card ms-rows">
        {#each ENG_ROWS as e (e)}
          {@const n = engNote(e, s)}
          {@const dead = e === 'antigravity'}
          {@const on = !dead && !s.engines_off.includes(e)}
          <div class="ms-er" data-engine={e}><span class="av {e}" aria-hidden="true"><Icon name={e} size="s" /></span><span class="ms-tx"><b>{engineTitle(e)}</b>{#if n}<span class="ms-l2"><span class="ms-st {n[1]}">{n[0]}</span></span>{/if}</span>
            {#if s.sign === 'engine' && s.kind !== 'stdio' && on && (e === 'claude' || e === 'codex')}<button class="ms-pill ms-eng-sign" onclick={() => openEngine(s, e)}>{t('msv.signIn')}</button>{/if}
            <button class="switch" class:on role="switch" aria-checked={on} aria-label={engineTitle(e)} data-e={e} disabled={dead || busy} onclick={() => toggleEngine(s, e)}></button></div>
        {/each}
      </div>
    {/snippet}
    {@render group(t('msv.engines'), engines, engAll, t('msv.enginesSub'))}

    {#snippet places()}
      <div class="ms-card ms-rows">
        {#each wsOf(s) as w (w)}
          {@const line = wsLine(s, w)}
          {@const desc = data.project(w)?.description}
          {@const note = s.workspaces.on.includes(w) ? s.state.apply?.[w]?.note : null}
          <label class="ms-wr" data-ws-row={w}><input type="checkbox" data-ws={w} checked={s.workspaces.on.includes(w)} disabled={busy} onchange={(e) => toggleWs(s, w, e.currentTarget)} /><Icon name="folder" size="s" /><span class="ms-tx"><b>{w}</b>{#if desc}<small class="ell">{desc}</small>{/if}{#if note}<span class="ms-st warn ms-ws-note">{note}</span>{/if}</span>
            {#if stopped(s, w)}<span class="chip">{t('msv.stopped')}</span>{:else if line}<span class="ms-st {line.tone}" class:mcp-health={!!line.health} class:ok={line.health === 'ok'} class:auth={line.health === 'auth'} class:fail={line.health === 'fail'} title={line.title}>{line.text}</span>{/if}</label>
        {/each}
        <label class="ms-wr"><input type="checkbox" data-later checked={s.workspaces.later} disabled={busy} onchange={(e) => toggleLater(s, e.currentTarget)} /><span class="ms-ic" aria-hidden="true"><Icon name="plus" size="s" /></span><span class="ms-tx"><b>{t('msv.later')}</b><small>{t('msv.laterText')}</small></span></label>
      </div>
    {/snippet}
    {@render group(t('msv.workspaces'), places, undefined, wsWords(s.workspaces.later, s.workspaces.on, true))}
    <button class="ghost ms-danger ms-remove" onclick={() => (win = { kind: 'remove', id: s.id })}><Icon name="trash" size="s" /> {t('msv.remove')}</button>

  {:else if ans}
    <p class="ms-intro">{t('msv.intro')}</p>
    {#snippet checkBar()}<span class="ms-when">{#if lastCheck && !checkingAll}{t('msv.checkedAt', { when: agoWords(lastCheck) })}{/if}</span><button class="ghost ms-xs mcp-health-check" disabled={checkingAll || !own.length} onclick={checkAll}><Icon name="refresh" size="s" /> {checkingAll ? t('msv.checking') : t('msv.check')}</button>{/snippet}
    {#snippet mine()}
      {#if own.length}
        <div class="ms-card ms-rows ms-list">
          {#each own as s (s.id)}
            {@const st = rowStatus(s)}
            <div class="ms-row mcp-row" data-mcp={s.name} data-id={s.id}>
              <button class="ms-main" aria-label={t('msv.open', { name: titleOf(s) })} onclick={() => page.open(s.id)}>{@render tile(s)}<span class="ms-tx"><b>{titleOf(s)}</b><span class="ms-l2">{#if st?.replaces}<span class="ms-st {st.tone}" class:mcp-health={!!st.health} class:fail={st.health === 'fail'} title={st.title}>{st.text}</span>{:else}<span class="mono ms-addr">{detailOf(s)}</span>{#if st}<span class="ms-st {st.tone}" class:mcp-health={!!st.health} class:auth={st.health === 'auth'} title={st.title}>{st.text}</span>{/if}{/if}</span></span>{#if !st?.act}<span class="ms-sum">{summary(s)}</span>{/if}</button>
              {#if st?.act}<button class="ms-pill ms-sign" onclick={() => openSign(s)}>{t('msv.signIn')}</button>{/if}
              <span class="ms-chev" aria-hidden="true"><Icon name="chevronRight" size="s" /></span>
            </div>
          {/each}
          <button class="ms-new" onclick={() => { q = ''; cat = 'all'; win = { kind: 'add' }; }}><span class="ms-logo dashed" aria-hidden="true"><Icon name="plus" size="s" /></span>{t('msv.addRow')}</button>
        </div>
      {:else}
        <div class="ms-empty"><b>{t('msv.emptyTitle')}</b><span>{t('msv.emptyText')}</span><button class="primary ms-add-first" onclick={() => { q = ''; cat = 'all'; win = { kind: 'add' }; }}><Icon name="plus" size="s" /> {t('msv.addRow')}</button></div>
      {/if}
    {/snippet}
    {@render group(t('msv.own'), mine, checkBar)}
    {#if ans.platform.length}
      {#snippet plat()}
        <div class="ms-card ms-rows">
          {#each ans!.platform as p (p.id)}
            <div class="ms-row mcp-row" data-mcp={p.name} data-id={p.id} data-platform>
              <button class="ms-main" aria-label={t('msv.open', { name: titleOf(p) })} onclick={() => page.open(p.id)}>{@render tile(p, '', true)}<span class="ms-tx"><b>{titleOf(p)}</b><span class="ms-l2"><span>{t('msv.byPlatform', { where: t('msv.whereBrowser') })}</span></span></span><span class="ms-sum">{wsWords(false, p.workspaces)}</span></button>
              <span class="ms-chev" aria-hidden="true"><Icon name="chevronRight" size="s" /></span>
            </div>
          {/each}
        </div>
      {/snippet}
      {@render group(t('msv.platform'), plat)}
    {/if}
    {#snippet master()}
      <div class="ms-card mcp-master"><div class="in"><div class="ms-set"><div><b>{t('mcpb.master', { brand })}</b><small>{t('msv.masterHint')}</small></div><button class="switch mcp-master-switch" class:on={brandOn} role="switch" aria-checked={brandOn} aria-label={t('mcpb.master', { brand })} disabled={masterBusy} onclick={setMaster}></button></div></div></div>
    {/snippet}
    {@render group(t('msv.brandGroup'), master)}
  {/if}
</div>

{#if win?.kind === 'add'}
  <MsWindow label={t('msv.addTitle')} cls="tall ms-add" focus=".ms-q input" onclose={closeWin}>
    <header class="ms-dh"><h2>{t('msv.addTitle')}</h2><span class="sp"></span>{#if own.length}<span class="chip">{tn('msv.added', own.length)}</span>{/if}<button class="icon ghost" aria-label={t('msv.close')} onclick={closeWin}><Icon name="x" /></button></header>
    <div class="ms-dq"><label class="ms-q"><Icon name="search" size="s" /><input bind:value={q} placeholder={t('msv.find')} aria-label={t('msv.find')} autocomplete="off" /></label><button class="ms-to-custom" onclick={() => openCustom()}><Icon name="plus" size="s" /> {t('msv.custom')}</button></div>
    <div class="ms-chips" role="group" aria-label={t('msv.cats')}>{#each ['all', ...CATALOG_CATS] as c (c)}<button aria-pressed={cat === c} data-cat-filter={c} onclick={() => (cat = c as 'all' | CatalogCat)}>{catName(c)}</button>{/each}</div>
    <div class="ms-db ms-catlist">
      {#if !catRows.length}<div class="ms-none"><span>{t('msv.none', { q })}</span><button onclick={() => openCustom()}><Icon name="plus" size="s" /> {t('msv.custom')}</button></div>
      {:else}
        <div class="ms-cnt">{t('msv.servers')} <span class="num">{catRows.length}</span></div>
        <div class="ms-cgrid">
          {#each catRows as c (c.id)}
            {@const has = added(c)}
            <div class="ms-cr" data-cat={c.id}><span class="ms-logo m" class:has class:brand={!!marks[c.id]} aria-hidden="true">{#if marks[c.id]}<img class="ms-mark" src={marks[c.id]} alt="" draggable="false" />{:else}{c.tile}{/if}</span><span class="ms-tx"><b>{entryTitle(c)}</b><small>{t(`mcc.${c.id}`)}</small></span>
              {#if has}<button class="ms-pill" onclick={() => manage(has)}>{t('msv.manage')}</button>{:else}<button class="ms-pill" disabled={!!picking} onclick={() => pick(c)}>{picking === c.id ? t('msv.adding') : t('msv.add')}</button>{/if}</div>
          {/each}
        </div>
      {/if}
    </div>
  </MsWindow>
{:else if win?.kind === 'custom'}
  <MsWindow label={t('msv.custom')} cls="mid ms-custom" focus="textarea.ms-paste" onclose={closeWin}>
    <header class="ms-dh"><button class="icon ghost" aria-label={t('msv.backToCatalog')} onclick={() => (win = { kind: 'add' })}><Icon name="chevronLeft" /></button><h2>{t('msv.custom')}</h2><span class="sp"></span><button class="icon ghost" aria-label={t('msv.close')} onclick={closeWin}><Icon name="x" /></button></header>
    <div class="ms-db">
      <label class="ms-fl"><span>{t('msv.pasteLabel')}</span><textarea class="mono ms-paste" rows={Math.min(8, Math.max(3, paste.split('\n').length))} bind:value={paste} oninput={onPaste} placeholder={t('msv.pastePh')} spellcheck="false"></textarea></label>
      <!-- (the two names in the hint are code: a mark around each splits the sentence, and they are set in mono) -->
      <p class="ms-hint">{#each t('msv.pasteHint', { block: '\u0001mcpServers\u0001', line: '\u0001claude mcp add …\u0001' }).split('\u0001') as part, i (i)}{#if i % 2}<span class="mono">{part}</span>{:else}{part}{/if}{/each}</p>
      <div class="ms-parsed">
        {#if parsing}<p class="muted sm" role="status">{t('msv.reading')}</p>{/if}
        {#if parseErr}<p class="ms-err" role="alert"><Icon name="alert" size="s" /><span>{parseErr}</span></p>
        {:else if parsed && parsed.length > 1}
          <div class="ms-cnt">{t('msv.foundN', { n: parsed.length })}</div>
          <div class="ms-card ms-rows">
            {#each parsed as p, i (i)}
              {@const taken = p.taken || ownNames.has(p.name)}
              <label class="ms-wr" class:taken data-parsed={p.name}><input type="checkbox" checked={!taken && pickMap[i] !== false} disabled={taken} onchange={(e) => (pickMap = { ...pickMap, [i]: e.currentTarget.checked })} /><span class="ms-tx"><b class="mono">{p.name}</b><small class="mono">{p.kind === 'stdio' ? `${t('msv.lineCmd')} · ${[p.command, ...p.args].join(' ')}` : `${t('msv.lineAddr')} · ${p.url}`}{#if p.headers.length || p.env.length}{' '}· {[...p.headers, ...p.env].map((r) => secretRow(r).name).join(', ')}{/if}</small></span>{#if taken}<span class="chip">{t('msv.taken')}</span>{/if}</label>
            {/each}
          </div>
        {:else if one}
          <div class="ms-fl2"><label class="ms-fl"><span>{t('msv.fName')}</span><input class="mono ms-one-name" bind:value={one.name} autocomplete="off" /></label>
            <label class="ms-fl"><span>{t('msv.kind')}</span><select class="ms-one-kind" bind:value={one.kind}><option value="http">{t('msv.kindHttp')}</option><option value="sse">{t('msv.kindSse')}</option><option value="stdio">{t('msv.kindStdio')}</option></select></label></div>
          {#if oneTaken}<p class="ms-err" role="alert"><Icon name="alert" size="s" /><span>{t('msv.takenName')}</span></p>{/if}
          {#if one.kind === 'stdio'}
            <div class="ms-fl2"><label class="ms-fl"><span>{t('msv.fCommand')}</span><input class="mono ms-one-command" bind:value={one.command} autocomplete="off" /></label><label class="ms-fl"><span>{t('msv.fArgs')}</span><input class="mono ms-one-args" bind:value={one.args} autocomplete="off" /></label></div>
            <div class="ms-fl"><span>{t('msv.fEnv')}</span>{@render kv(one.env, 'var', false, () => {})}</div>
          {:else}
            <label class="ms-fl"><span>{t('msv.fUrl')}</span><input class="mono ms-one-url" bind:value={one.url} autocomplete="off" /></label>
            <div class="ms-fl"><span>{t('msv.fHeaders')}</span>{@render kv(one.headers, 'header', false, () => {})}</div>
            <label class="ms-chk" class:off={!brandOn}><input type="checkbox" class="ms-one-brand" bind:checked={one.brand} disabled={!brandOn} /><span><b>{t('msv.brandOpt', { brand })}</b><small>{brandOn ? t('msv.brandOptHint') : t('msv.brandOptOff')}</small></span></label>
          {/if}
        {/if}
      </div>
      {#if addErr}<p class="ms-err ms-add-err" role="alert"><Icon name="alert" size="s" /><span>{addErr}</span></p>{/if}
    </div>
    <footer class="ms-df"><span class="sp"></span><button onclick={() => (win = { kind: 'add' })}>{t('msv.cancel')}</button><button class="primary ms-go" disabled={!canAdd} onclick={addCustom}>{addLabel}</button></footer>
  </MsWindow>
{:else if win?.kind === 'sign' && winServer && sign}
  {@const s = winServer}
  <MsWindow label={t('msv.signTitle', { title: titleOf(s) })} cls="narrow ms-sign" focus="input.mcp-brand-paste" onclose={closeWin}>
    <div class="mcp-brand-auth" data-mcp={s.name} data-phase={sign.phase} style="display: contents">
      <header class="ms-dh"><span class="sp"></span><button class="icon ghost" aria-label={t('msv.close')} onclick={cancelSign}><Icon name="x" /></button></header>
      <div class="ms-db ms-signin">
        {@render tile(s, 'l')}
        <h2>{t('msv.signTitle', { title: titleOf(s) })}</h2>
        <p class="muted sm mcp-brand-once" style="margin: 0">{t('msv.signOnce', { brand })}</p>
        <ol>
          <li><b>{t('msv.signStep1')}</b>
            {#if sign.phase === 'starting'}<p class="muted sm" role="status" style="margin: 8px 0 0">{sign.error ? '' : t('mcpb.starting')}</p>
            {:else}<div class="row"><a class="btn primary ms-pill mcp-brand-open" href={sign.link} target="_blank" rel="noopener"><Icon name="ext" size="s" /> {t('msv.signOpen')}</a><button class="mcp-brand-copy" onclick={copyLink}><Icon name="copy" size="s" /> {t('msv.signCopy')}</button></div>{/if}</li>
          <li><b>{t('msv.signStep2')}</b><small class="mcp-brand-hint">{t('msv.signStep2Hint', { url: `${CALLBACK}…` })}</small><input class="mono mcp-brand-paste" placeholder="http://localhost:33418/callback?code=…&state=…" aria-label={t('msv.signAddr')} disabled={sign.phase === 'finishing'} bind:value={sign.pasted} oninput={() => { if (sign?.error) sign = { ...sign, error: '' }; }} onkeydown={(e) => { if (e.key === 'Enter') void finishSign(s); }} /></li>
        </ol>
        {#if sign.error}<p class="ms-err mcp-brand-err" role="alert"><Icon name="alert" size="s" /><span>{sign.error}</span></p>{/if}
      </div>
      <footer class="ms-df"><span class="muted">{t('msv.signTtl')}</span><span class="sp"></span><button class="mcp-brand-cancel" onclick={cancelSign}>{t('msv.cancel')}</button><button class="primary mcp-brand-finish" disabled={sign.phase !== 'link'} onclick={() => finishSign(s)}>{sign.phase === 'finishing' ? t('mcpb.finishing') : t('msv.signFinish')}</button></footer>
    </div>
  </MsWindow>
{:else if win?.kind === 'remove' && winServer}
  {@const s = winServer}
  <MsWindow label={t('msv.removeQ', { title: titleOf(s) })} cls="small ms-yes" onclose={closeWin}>
    <div class="ms-db"><h2>{t('msv.removeQ', { title: titleOf(s) })}</h2><p class="muted">{t('msv.removeText')}</p></div>
    <footer class="ms-df"><span class="sp"></span><button onclick={closeWin}>{t('msv.cancel')}</button><button class="danger ms-remove-yes" disabled={busy} onclick={() => remove(s)}>{t('msv.removeOk')}</button></footer>
  </MsWindow>
{:else if win?.kind === 'engine' && winServer && eng}
  {@const s = winServer}
  {@const wss = engWsOf(s)}
  <MsWindow label={t('mcpa.title', { name: s.name })} cls="mid mcp-auth" onclose={closeWin}>
    <header class="ms-dh"><h2>{t('mcpa.title', { name: s.name })}</h2><span class="sp"></span><button class="icon ghost" aria-label={t('mcpa.close')} onclick={closeEngine}><Icon name="x" /></button></header>
    <div class="ms-db">
      {#if !wss.length}<p class="muted sm">{t('msv.engNoWs')}</p>
      {:else}
        <div class="ms-fl2">
          <label class="ms-fl"><span>{t('msv.engWs')}</span><select class="ms-eng-ws" value={eng.ws} onchange={(e) => startEngine(s, e.currentTarget.value, eng!.engine)}>{#each wss as w (w)}<option value={w}>{w}</option>{/each}</select></label>
          <div class="ms-fl"><span>{t('msv.engine')}</span><span class="seg" role="group" aria-label={t('msv.engine')}>{#each ['claude', 'codex'] as e (e)}<button type="button" class:active={eng.engine === e} aria-pressed={eng.engine === e} onclick={() => startEngine(s, eng!.ws, e as 'claude' | 'codex')}>{engineTitle(e)}</button>{/each}</span></div>
        </div>
        <p class="muted sm" style="margin: 0">{t('mcpa.hint')}</p>
        {#if eng.error}<p class="ms-err" role="alert"><Icon name="alert" size="s" /><span>{t('mcpa.failed', { e: eng.error })}</span></p>{/if}
        {#if eng.pty}<div class="login-term ms-term">{#key eng.pty}<Term project={eng.ws} id={eng.pty} onexit={(code) => { if (eng) eng = { ...eng, done: true, code }; }} />{/key}</div>{:else if !eng.error}<p class="muted sm">{t('mcpa.starting')}</p>{/if}
        {#if eng.pty && !eng.done}<div class="row"><input class="mono mcp-auth-paste" style="flex: 1" placeholder={t('mcpa.paste')} aria-label={t('mcpa.paste')} bind:value={eng.paste} onkeydown={(e) => { if (e.key === 'Enter') void engPaste(); }} /><button disabled={!eng.paste.trim()} onclick={engPaste}>{t('mcpa.pasteDo')}</button></div>{/if}
        {#if eng.done}<p class="muted sm" style="margin: 0">{t('mcpa.done', { code: eng.code ?? 0 })}</p>{/if}
      {/if}
    </div>
    <footer class="ms-df">{#if wss.length}<button class="ghost" onclick={() => startEngine(s, eng!.ws, eng!.engine, true)}>{t('mcpa.logout')}</button>{/if}<span class="sp"></span><button onclick={closeEngine}>{t('mcpa.close')}</button></footer>
  </MsWindow>
{/if}
