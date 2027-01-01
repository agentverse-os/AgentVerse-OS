<script lang="ts">
  // "Settings → Skills" (it took the place of the tab "Skills" of "Bots → Roles"): the installation's catalog of skills on
  // the service's `/agents/api/skills*` routes — the list (all, own, proposed by agents; a search), the page of a skill
  // (the decision on a proposed one, the text edited in place, how it reaches an agent) and the window "New skill" (a
  // pasted SKILL.md fills its fields). The catalog the composer's popover and the roles' checkboxes read is `data.skills`:
  // it is kept up to date from here.
  import { onMount, untrack } from 'svelte';
  import { data } from '../state.svelte';
  import { agents, type Skill, type AgentDef } from '../api';
  import { t, tn, fmt, locale } from '../i18n';
  import { toast, toasts } from '../toast.svelte';
  import Icon from '../Icon.svelte';
  import MsWindow from '../ui/MsWindow.svelte';
  import { SettingsPage } from '../settingsPage.svelte';
  import '../mcpskills.css';

  const MAX_BODY = 12000;
  const NAME_RE = /^[a-z0-9][a-z0-9-]{0,39}$/;
  let loading = $state(false); let loadErr = $state(''); let loaded = $state(false);
  let roles = $state<AgentDef[]>([]);
  const msg = (e: unknown) => (e instanceof Error ? e.message : String(e));
  async function load() {
    loading = true; loadErr = '';
    const [sk, ag] = await Promise.allSettled([agents.skills(), agents.agentsList()]);
    if (sk.status === 'fulfilled') { data.skills = sk.value.skills; loaded = true; } else loadErr = msg(sk.reason);
    if (ag.status === 'fulfilled') roles = ag.value.agents;
    loading = false;
  }
  const page = new SettingsPage('skills');
  onMount(() => { void load(); return page.mount(); });

  let saidId = 0;
  function said(text: string, kind: 'ok' | 'bad' = 'ok') { if (saidId) toasts.drop(saidId); saidId = toast(text, kind); }
  const proposed = (k: Skill) => k.source !== 'user';
  const proposer = (k: Skill) => (k.source.startsWith('agent:') ? roles.find((a) => `agent:${a.id}` === k.source)?.name ?? '' : '');
  const day = (ts: number) => fmt.date(ts * 1000, { day: 'numeric', month: 'short' });
  const meta = (k: Skill) => (proposed(k) ? `${proposer(k) ? t('skl.by', { name: proposer(k) }) : t('skl.byGone')} · ${day(k.created_at)}` : `${k.agents?.length ? tn('skl.roles', k.agents.length) : t('skl.noRoles')} · ${day(k.updated_at)}`);
  function upsert(k: Skill) { const i = data.skills.findIndex((x) => x.name === k.name); data.skills = i < 0 ? [k, ...data.skills] : data.skills.map((x) => (x.name === k.name ? { ...x, ...k, agents: k.agents ?? x.agents } : x)); }

  // ---- the list
  let tab = $state<'all' | 'user' | 'agent'>('all'); let q = $state('');
  const inTab = (k: Skill, tb: string) => tb === 'all' || (tb === 'user' ? !proposed(k) : proposed(k));
  const rows = $derived.by(() => { const s = q.trim().toLowerCase(); return data.skills.filter((k) => inTab(k, tab) && (!s || `${k.name} ${k.description}`.toLowerCase().includes(s))); });
  const TABS = $derived<[typeof tab, string][]>([['all', t('skl.all')], ['user', t('skl.own')], ['agent', t('skl.proposed')]]);

  // ---- the page of a skill: its text edited in place
  const cur = $derived(page.id ? data.skills.find((k) => k.name === page.id) ?? null : null);
  let draft = $state<{ name: string; at: number; description: string; body: string } | null>(null);
  const dirty = $derived(!!draft && !!cur && draft.name === cur.name && (draft.description !== cur.description || draft.body !== cur.body));
  $effect(() => { const k = cur; untrack(() => { if (!k) { draft = null; return; } if (!draft || draft.name !== k.name || (draft.at !== k.updated_at && !dirty)) draft = { name: k.name, at: k.updated_at, description: k.description, body: k.body }; }); });
  let busy = $state(false);
  async function save() {
    const k = cur, d = draft; if (!k || !d || !dirty || busy) return;
    if (!d.body.trim()) { said(t('skl.noBody'), 'bad'); return; }
    if (d.body.length > MAX_BODY) { said(t('skl.tooLong'), 'bad'); return; }
    busy = true;
    try { const r = await agents.skillUpdate(k.name, { description: d.description, body: d.body }); upsert(r); draft = { name: r.name, at: r.updated_at, description: r.description, body: r.body }; said(t('skl.saved', { name: k.name })); }
    catch (e) { said(msg(e), 'bad'); } finally { busy = false; }
  }
  async function accept(k: Skill) {
    if (busy) return; busy = true;
    try { const r = await agents.skillAccept(k.name); upsert(r); said(t('skl.accepted', { name: k.name })); } catch (e) { said(msg(e), 'bad'); } finally { busy = false; }
  }

  // ---- windows: a yes to a deletion or a rejection, a new skill
  let win = $state<{ kind: 'delete' | 'reject'; name: string } | { kind: 'new' } | null>(null);
  async function drop(name: string, reject: boolean) {
    if (busy) return; busy = true;
    try { await agents.skillDelete(name); data.skills = data.skills.filter((k) => k.name !== name); win = null; if (page.id === name) page.back(); said(t(reject ? 'skl.rejected' : 'skl.deleted', { name })); }
    catch (e) { said(msg(e), 'bad'); } finally { busy = false; }
  }
  let nw = $state({ paste: '', name: '', description: '', body: '', error: '' });
  function openNew() { nw = { paste: '', name: '', description: '', body: '', error: '' }; win = { kind: 'new' }; }
  /** A SKILL.md pasted whole: the name and the description from its header (YAML between two `---` lines), the rest is the
   *  procedure. A text without a header is the procedure. */
  function fromSkillMd(text: string) {
    const m = text.replace(/\r\n/g, '\n').match(/^\s*---\n([\s\S]*?)\n---[ \t]*\n?([\s\S]*)$/);
    if (!m) { if (text.trim()) nw.body = text.trim(); return; }
    const field = (k: string) => m[1].match(new RegExp(`^${k}:[ \\t]*(.*)$`, 'm'))?.[1].trim().replace(/^(["'])(.*)\1$/, '$2');
    const name = field('name'), description = field('description');
    if (name) nw.name = name; if (description) nw.description = description; nw.body = m[2].trim();
  }
  async function create() {
    const name = nw.name.trim(), body = nw.body.trim();
    if (!NAME_RE.test(name)) { nw.error = t('skl.badName'); return; }
    if (data.skills.some((k) => k.name === name)) { nw.error = t('skl.taken', { name }); return; }
    if (!body) { nw.error = t('skl.noBody'); return; }
    if (body.length > MAX_BODY) { nw.error = t('skl.tooLong'); return; }
    busy = true; nw.error = '';
    try { const r = await agents.skillCreate({ name, description: nw.description.trim(), body }); upsert(r); win = null; page.open(r.name); said(t('skl.created', { name })); }
    catch (e) { nw.error = msg(e); } finally { busy = false; }
  }
</script>

{#snippet group(title: string, body: import('svelte').Snippet)}
  <section class="ms-g"><div class="ms-gh"><div><h3>{title}</h3></div></div>{@render body()}</section>
{/snippet}

<div class="ms-page skills-tab" data-ms-page={cur ? 'skill' : 'list'}>
  {#if loadErr}<div class="ms-err load-error" role="alert"><Icon name="alert" size="s" /><span style="flex: 1">{loadErr}</span><button class="sm" disabled={loading} onclick={load}>{t('sx.retry')}</button></div>{/if}
  {#if !loaded && loading}<p class="muted sm" role="status">{t('common.loading')}</p>{/if}

  {#if loaded && page.id && !cur}
    <div class="ms-empty"><b>{t('skl.notFound')}</b><button onclick={() => page.back()}>{t('skl.toList')}</button></div>
  {:else if cur && draft}
    {@const k = cur}
    {@const by = proposer(k)}
    <header class="ms-head"><button class="icon ms-back" aria-label={t('skl.back')} title={t('skl.back')} onclick={() => page.back()}><Icon name="chevronLeft" /></button><span class="ms-logo l" aria-hidden="true"><Icon name="book" /></span><div class="ms-tx"><h2 class="mono">{k.name}</h2><span>{proposed(k) ? t('skl.proposedAt', { when: day(k.created_at) }) : t('skl.ownChanged', { when: day(k.updated_at) })}</span></div></header>
    {#if proposed(k)}
      <div class="ms-card sk-ask"><div class="in"><div class="ms-set"><div><b><Icon name="alert" size="s" />{by ? t('skl.askTitle', { name: by }) : t('skl.askTitleGone')}</b><small>{t('skl.askText')}</small></div><span class="row"><button class="sk-reject" disabled={busy} onclick={() => (win = { kind: 'reject', name: k.name })}>{t('skl.reject')}</button><button class="primary sk-accept" disabled={busy} onclick={() => accept(k)}>{t('skl.accept')}</button></span></div></div></div>
    {/if}
    {#snippet text()}
      <div class="ms-card ms-conn sk-form"><div class="in">
        <label class="ms-fl"><span>{t('skl.when')}</span><input class="sk-desc" bind:value={draft!.description} disabled={busy} maxlength="160" /></label>
        <label class="ms-fl"><span>{t('skl.body')} <i class="num">{t('skl.chars', { n: draft!.body.length.toLocaleString(locale()) })}</i></span><textarea class="mono sk-body" rows={Math.min(14, Math.max(5, draft!.body.split('\n').length + 1))} bind:value={draft!.body} disabled={busy} spellcheck="false"></textarea></label>
        {#if dirty}<div class="ms-save"><span class="muted">{t('msv.dirty')}</span><button disabled={busy} onclick={() => (draft = { name: k.name, at: k.updated_at, description: k.description, body: k.body })}>{t('msv.cancel')}</button><button class="primary sk-save" disabled={busy} onclick={save}>{busy ? t('msv.saving') : t('msv.save')}</button></div>{/if}
      </div></div>
    {/snippet}
    {@render group(t('skl.text'), text)}
    {#if !proposed(k)}
      {#snippet how()}
        <div class="ms-card ms-rows sk-how">
          <div class="ms-er"><span class="ms-ic" aria-hidden="true"><Icon name="chat" size="s" /></span><span class="ms-tx"><b>{t('skl.inChat')}</b><span class="ms-l2">{t('skl.inChatText')}</span></span></div>
          <div class="ms-er"><span class="ms-ic" aria-hidden="true"><Icon name="bot" size="s" /></span><span class="ms-tx"><b>{t('skl.inRoles')}</b><span class="ms-l2">{#if k.agents?.length}{t('skl.inRolesText')} <span class="sk-chips">{#each k.agents as r (r)}<span class="chip">{r}</span>{/each}</span>{:else}{t('skl.inRolesNone')}{/if}</span></span></div>
          <div class="ms-er"><span class="av claude" aria-hidden="true"><Icon name="claude" size="s" /></span><span class="ms-tx"><b>{t('skl.asFile')}</b><span class="ms-l2">{#each t('skl.asFileText', { path: `\u0001~/.claude/skills/${k.name}/\u0001`, cmd: `\u0001/${k.name}\u0001` }).split('\u0001') as part, i (i)}{#if i % 2}<span class="mono">{part}</span>{:else}{part}{/if}{/each}</span></span></div>
        </div>
      {/snippet}
      {@render group(t('skl.how'), how)}
      <button class="ghost ms-danger sk-del" onclick={() => (win = { kind: 'delete', name: k.name })}><Icon name="trash" size="s" /> {t('skl.delete')}</button>
    {/if}
  {:else if loaded}
    <p class="ms-intro">{t('skl.intro')}</p>
    <div class="sk-tools">
      <div class="sk-tabs" role="tablist" aria-label={t('skl.show')}>{#each TABS as [k, l] (k)}<button role="tab" aria-selected={tab === k} data-tab={k} onclick={() => (tab = k)}>{l}<span class="num">{data.skills.filter((x) => inTab(x, k)).length}</span></button>{/each}</div>
      <span class="sp"></span>
      <label class="ms-q"><Icon name="search" size="s" /><input class="sk-q" bind:value={q} placeholder={t('skl.find')} aria-label={t('skl.find')} autocomplete="off" /></label>
      <button class="primary sk-new" onclick={openNew}><Icon name="plus" size="s" /> {t('skl.new')}</button>
    </div>
    <div class="ms-card ms-rows sk-list">
      {#each rows as k (k.name)}
        <button class="sk-row" data-skill={k.name} onclick={() => page.open(k.name)}><span class="sk-l1"><b class="mono">{k.name}</b>{#if proposed(k)}<span class="chip warn">{t('skl.waits')}</span>{/if}<span class="sk-meta">{meta(k)}</span></span><span class="sk-d">{k.description}</span></button>
      {:else}
        <div class="ms-none"><span>{q.trim() ? t('skl.none', { q: q.trim() }) : t('skl.empty')}</span>{#if q.trim()}<button onclick={() => (q = '')}>{t('skl.clear')}</button>{/if}</div>
      {/each}
    </div>
  {/if}
</div>

{#if win?.kind === 'delete' || win?.kind === 'reject'}
  {@const w = win}
  {@const k = data.skills.find((x) => x.name === w.name)}
  {@const by = k ? proposer(k) : ''}
  <MsWindow label={w.kind === 'reject' ? t('skl.rejectQ', { name: w.name }) : t('skl.deleteQ', { name: w.name })} cls="small ms-yes" onclose={() => (win = null)}>
    <div class="ms-db"><h2>{w.kind === 'reject' ? t('skl.rejectQ', { name: w.name }) : t('skl.deleteQ', { name: w.name })}</h2>
      <p class="muted">{#if w.kind === 'reject'}{by ? t('skl.rejectText', { agent: by }) : t('skl.rejectTextGone')}{:else}{k?.agents?.length ? `${t('skl.deleteRoles', { list: k.agents.join(', ') })} ` : ''}{t('skl.deleteFinal')}{/if}</p></div>
    <footer class="ms-df"><span class="sp"></span><button onclick={() => (win = null)}>{t('msv.cancel')}</button><button class="danger sk-del-yes" disabled={busy} onclick={() => drop(w.name, w.kind === 'reject')}>{w.kind === 'reject' ? t('skl.rejectOk') : t('skl.deleteOk')}</button></footer>
  </MsWindow>
{:else if win?.kind === 'new'}
  <MsWindow label={t('skl.newTitle')} cls="mid sk-new-win" focus="textarea.sk-paste" onclose={() => (win = null)}>
    <header class="ms-dh"><h2>{t('skl.newTitle')}</h2><span class="sp"></span><button class="icon ghost" aria-label={t('msv.close')} onclick={() => (win = null)}><Icon name="x" /></button></header>
    <div class="ms-db">
      <label class="ms-fl"><span>{t('skl.paste')}</span><textarea class="mono sk-paste" rows="3" bind:value={nw.paste} oninput={() => { nw.error = ''; fromSkillMd(nw.paste); }} placeholder={t('skl.pastePh')} spellcheck="false"></textarea></label>
      <div class="ms-or"><span>{t('skl.or')}</span></div>
      <label class="ms-fl"><span>{t('skl.name')}</span><input class="mono sk-new-name" bind:value={nw.name} oninput={() => (nw.error = '')} placeholder="release-notes" autocomplete="off" maxlength="40" /><small>{t('skl.nameHint')}</small></label>
      <label class="ms-fl"><span>{t('skl.when')}</span><input class="sk-new-desc" bind:value={nw.description} placeholder={t('skl.whenPh')} maxlength="160" /></label>
      <label class="ms-fl"><span>{t('skl.body')}</span><textarea class="mono sk-new-body" rows="7" bind:value={nw.body} oninput={() => (nw.error = '')} placeholder={t('skl.bodyPh')} spellcheck="false"></textarea></label>
      {#if nw.error}<p class="ms-err" role="alert"><Icon name="alert" size="s" /><span>{nw.error}</span></p>{/if}
    </div>
    <footer class="ms-df"><span class="sp"></span><button onclick={() => (win = null)}>{t('msv.cancel')}</button><button class="primary sk-create" disabled={busy} onclick={create}>{t('skl.create')}</button></footer>
  </MsWindow>
{/if}
