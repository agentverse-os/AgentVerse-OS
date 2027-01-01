<!-- "Bot templates": the templates in groups, and beside the list what the chosen one is — how it writes, what it does first, what is inside.
     Where two columns do not fit (a phone, an unfolded foldable upright) the template is a second step with "‹ All templates", and the browser's
     Back returns to the list, as from the page of an MCP server (settingsPage.svelte.ts). "Use this template…" makes nothing: it opens the form
     of a new bot, filled in. Both texts a template puts into a bot — its personality and the text of its job — can be read here whole, as the
     bot will get them; what is said of a service is its real state in the workspace the bot is made for, not a word that is always there. -->
<script lang="ts">
  import './mcpskills.css';
  import { onMount, tick } from 'svelte';
  import MsWindow from './ui/MsWindow.svelte';
  import Icon from './Icon.svelte';
  import BotAvatar from './BotAvatar.svelte';
  import { ui, data } from './state.svelte';
  import { t } from './i18n';
  import { BOT_TEMPLATES, TEMPLATE_GROUPS, soulOf, mcpStateOf, type BotTemplate } from './botTemplates';
  import { mcpReg, type McpServerRec } from './mcpServers';
  import { MCP_CATALOG } from './mcpCatalog';
  let { workspace = null, start = null, onuse, onclose }: { workspace?: string | null; start?: string | null; onuse: (id: string | null) => void; onclose: () => void } = $props();
  /** the width from which the template stands beside the list */
  const TWO = 740;
  let width = $state(typeof innerWidth === 'number' ? Math.min(920, innerWidth - 32) : 920);
  const wide = $derived(width >= TWO);
  let sel = $state<string>((() => start && BOT_TEMPLATES.some((x) => x.id === start) ? start : BOT_TEMPLATES[0].id)());
  const cur = $derived(BOT_TEMPLATES.find((x) => x.id === sel) ?? BOT_TEMPLATES[0]);
  /** where two columns do not fit: the template is shown instead of the list */
  let opened = $state(false);
  let box = $state<HTMLDivElement | null>(null);
  const jobs = $derived(data.knows('bot_jobs') === true);

  // ---- the services a template can use: the installation's list, read once when the window opens; until it is read — nothing is said
  let servers = $state<McpServerRec[] | null>(null);
  onMount(() => { mcpReg.list().then((a) => { servers = a.servers; }, () => { servers = null; }); });
  const mcpOf = (x: BotTemplate) => (x.mcp && servers && workspace ? mcpStateOf(servers, x.mcp, workspace) : null);

  // ---- the second step has an entry of its own in the browser's history: Back returns to the list
  type HState = Record<string, unknown> | null;
  const here = () => typeof (history.state as HState)?.botTemplate === 'string';
  // (left by anything but Back: the entry goes with the window — a dead one would swallow the next Back of a phone)
  const dropEntry = () => { if (here()) history.back(); };
  const row = (id: string) => box?.querySelector<HTMLElement>(`[data-template="${id}"]`);
  function shut() { if (!opened) return; opened = false; void tick().then(() => { const r = row(sel); r?.scrollIntoView({ block: 'nearest' }); r?.focus({ preventScroll: true }); }); }
  onMount(() => {
    // (a page reloaded on that entry: the window is not open, the key goes out of the entry)
    if (here()) { const { botTemplate: _gone, ...rest } = history.state as Record<string, unknown>; history.replaceState(rest, ''); }
    const pop = () => { if (!here()) shut(); };
    window.addEventListener('popstate', pop);
    return () => { window.removeEventListener('popstate', pop); dropEntry(); };
  });
  function choose(id: string) {
    sel = id; if (wide) return;
    opened = true; const entry = { ...((history.state as HState) ?? {}), botTemplate: id }; if (here()) history.replaceState(entry, ''); else history.pushState(entry, '');
    void tick().then(() => box?.closest('.ms-win')?.querySelector<HTMLElement>('[data-template-back]')?.focus({ preventScroll: true }));
  }
  function back() { if (here()) history.back(); else shut(); }
  // (the window grew to two columns with a template open: the list is beside it again, and there is nothing to go back from)
  $effect(() => { if (wide && opened) { opened = false; dropEntry(); } });
  /** the arrows go through the templates of all the groups; beside the list the one with the focus is the one shown */
  function keys(e: KeyboardEvent) {
    if (!['ArrowDown', 'ArrowUp', 'Home', 'End'].includes(e.key)) return;
    const all = [...(box?.querySelectorAll<HTMLElement>('[data-template]') ?? [])]; const at = all.indexOf(document.activeElement as HTMLElement); if (at < 0) return;
    e.preventDefault();
    const to = all[e.key === 'Home' ? 0 : e.key === 'End' ? all.length - 1 : Math.min(all.length - 1, Math.max(0, at + (e.key === 'ArrowDown' ? 1 : -1)))];
    to.focus(); to.scrollIntoView({ block: 'nearest' }); if (wide && to.dataset.template) sel = to.dataset.template;
  }
  const title = (id: string) => MCP_CATALOG.find((c) => c.id === id)?.title ?? id;
</script>

{#snippet part(icon: 'bot' | 'calendar' | 'globe' | 'shield', name: string, note: string)}
  <span class="pi"><Icon name={icon} size="s" /></span><div class="pt"><span>{name}</span><small>{note}</small></div>
{/snippet}

{#snippet detail(x: BotTemplate)}
  {@const m = mcpOf(x)}
  <div class="bt-detail" role="region" aria-label={t('bt.about', { name: x.name })} data-template-shown={x.id}>
    <div class="bt-who"><BotAvatar avatar={x.avatar} size={56} /><div class="who"><h3>{x.name}</h3><span class="muted sm">{t(`bt.g.${x.group}`)}</span></div></div>
    <p>{t(`bt.${x.id}.line`)}</p>
    <div class="says"><span class="muted sm">{t('bt.says')}</span><p>{t(`bt.${x.id}.s1`)}</p><p>{t(`bt.${x.id}.s2`)}</p></div>
    <div><h4>{t('bt.first')}</h4><p>{t(`bt.${x.id}.first`)}</p></div>
    <div><h4>{t('bt.inside')}</h4>
      <ul class="parts">
        <li data-part="soul">{@render part('bot', t('bt.soul'), t('bt.soulNote'))}
          <details><summary>{t('bt.read')}</summary><div class="txt" lang="en" data-template-soul>{soulOf(x)}</div></details></li>
        {#if x.job && jobs}
          <li data-part="job">{@render part('calendar', t(`bt.${x.id}.when`), t(`bt.${x.id}.job`))}<span class="st" data-job-off>{t('bt.off')}</span>
            <details><summary>{t('bt.jobText')}</summary><div class="txt" lang="en" data-template-job>{x.job.text}</div></details></li>
        {/if}
        {#if x.mcp}
          <li data-part="mcp" data-mcp-state={m ?? undefined}>{@render part('globe', `${title(x.mcp)} · ${t('bt.optional')}`, t(`bt.${x.mcp}`))}
            {#if m}<span class="st" class:ok={m === 'ok'} class:warn={m !== 'ok'}>{t(`bt.mcp.${m}`)}</span>
              {#if m !== 'ok'}<button type="button" class="link go" onclick={() => { onclose(); ui.openMcp(workspace ?? ''); }}>{t('bt.mcp.open')}</button>{/if}{/if}</li>
        {/if}
        <li data-part="can">{@render part('shield', t('bt.can'), `${t(x.writes ? 'bt.writes' : 'bt.noWrites')}. ${t('bt.hands')}.`)}</li>
      </ul>
    </div>
  </div>
{/snippet}

<MsWindow label={t('bt.title')} cls="tall bt-win" focus={`[data-template="${sel}"]`} {onclose}>
  <div class="ms-dh">
    {#if opened}<button type="button" class="ghost" data-template-back onclick={back}><Icon name="chevronLeft" size="s" /> {t('bt.all')}</button><span class="sp"></span>
    {:else}<h2>{t('bt.title')}</h2><span class="sp"></span><button type="button" data-template-blank onclick={() => onuse(null)}><Icon name="plus" size="s" /> {t('bt.blank')}</button>{/if}
    <button type="button" class="icon ghost" aria-label={t('common.close')} title={t('common.close')} data-template-close onclick={onclose}><Icon name="x" /></button>
  </div>
  <div class="bt-body" class:two={wide} bind:this={box} bind:clientWidth={width}>
    {#if wide || !opened}
      <!-- svelte-ignore a11y_no_noninteractive_element_interactions -->
      <div class="bt-list" role="group" aria-label={t('bt.title')} onkeydown={keys}>
        {#each TEMPLATE_GROUPS as g (g)}
          <h3 class="g">{t(`bt.g.${g}`)}</h3>
          {#each BOT_TEMPLATES.filter((x) => x.group === g) as x (x.id)}
            <button type="button" class="bt-row" class:on={wide && sel === x.id} aria-pressed={wide ? sel === x.id : undefined} data-template={x.id} onclick={() => choose(x.id)}>
              <BotAvatar avatar={x.avatar} size={40} />
              <span class="rt"><span class="rn"><b>{x.name}</b>{#if x.job && jobs}<small>{t(`bt.${x.id}.often`)}</small>{/if}</span><span class="rl">{t(`bt.${x.id}.line`)}</span></span>
            </button>
          {/each}
        {/each}
      </div>
    {/if}
    {#if wide || opened}
      <div class="bt-side">
        {#key cur.id}{@render detail(cur)}{/key}
        <div class="bt-foot"><button type="button" class="primary" data-template-use onclick={() => onuse(cur.id)}>{t('bt.use')}</button></div>
      </div>
    {/if}
  </div>
</MsWindow>

<style>
  .bt-body { flex: 1 1 auto; min-height: 0; min-width: 0; display: grid; grid-template-columns: minmax(0, 1fr); border-top: 1px solid var(--line-1); }
  .bt-body.two { grid-template-columns: minmax(0, 1fr) minmax(0, 372px); }
  .bt-list { min-height: 0; overflow: hidden auto; overscroll-behavior: contain; padding: 4px 8px 16px; }
  .g { margin: 0; padding: 12px 10px 4px; font-size: 12px; font-weight: 500; color: var(--fg-3); }
  .bt-row { display: grid; grid-template-columns: 40px minmax(0, 1fr); gap: 12px; align-items: center; width: 100%; height: auto; min-height: 56px; padding: 8px 10px; border: 0; border-radius: var(--r-2); background: transparent; color: var(--fg-1); text-align: start; white-space: normal; }
  .bt-row { scroll-margin: 8px; }
  .bt-row:hover { background: var(--bg-3); }
  .bt-row.on { background: var(--accent-soft); }
  .bt-row:focus-visible { outline: 2px solid var(--accent); outline-offset: -2px; }
  .rt { min-width: 0; display: block; }
  .rn { display: flex; flex-wrap: wrap; justify-content: space-between; align-items: baseline; gap: 0 12px; }
  .rn b { font-weight: 600; overflow-wrap: anywhere; min-width: 0; }
  .rn small { font-size: 11.5px; color: var(--fg-3); }
  .rl { display: block; font-size: 12.5px; line-height: 1.4; color: var(--fg-2); overflow-wrap: anywhere; }
  .bt-side { min-height: 0; min-width: 0; display: flex; flex-direction: column; }
  .two > .bt-side { border-left: 1px solid var(--line-1); background: var(--bg-1); }
  .bt-detail { flex: 1 1 auto; min-height: 0; overflow: hidden auto; overscroll-behavior: contain; padding: 18px; display: grid; gap: 16px; align-content: start; overflow-wrap: anywhere; font-size: 13.5px; line-height: 1.5; }
  .bt-detail p { margin: 0; }
  .bt-who { display: flex; gap: 14px; align-items: center; min-width: 0; }
  .who { min-width: 0; }
  .who h3 { margin: 0; font-size: 16px; font-weight: 650; line-height: 1.3; }
  .bt-detail h4 { margin: 0 0 4px; font-size: 12px; font-weight: 500; color: var(--fg-3); }
  .says { display: grid; gap: 6px; padding: 10px 12px; border: 1px solid var(--line-2); border-radius: var(--r-2); background: var(--bg-2); }
  .parts { list-style: none; margin: 0; padding: 0; }
  .parts > li { display: grid; grid-template-columns: 18px minmax(0, 1fr) auto; gap: 2px 10px; padding: 10px 0; align-items: start; }
  .parts > li + li { border-top: 1px solid var(--line-1); }
  .pi { color: var(--fg-2); padding-top: 2px; line-height: 0; }
  .pt { min-width: 0; } .pt > span { display: block; } .pt small { display: block; font-size: 12px; line-height: 1.45; color: var(--fg-3); }
  .st { font-size: 12px; color: var(--fg-3); padding-top: 1px; max-width: 130px; text-align: end; }
  .st.ok { color: var(--ok); } .st.warn { color: var(--warn-text, var(--warn)); }
  .parts details, .parts .go { grid-column: 2 / -1; }
  .parts .go { justify-self: start; min-height: 24px; padding: 2px 0; font-size: 12.5px; }
  summary { cursor: pointer; padding: 3px 0; font-size: 12.5px; color: var(--accent); }
  summary:focus-visible { outline: 2px solid var(--accent); outline-offset: 2px; border-radius: 4px; }
  .txt { margin-top: 4px; padding: 2px 0 2px 12px; border-left: 2px solid var(--line-3); white-space: pre-wrap; font-size: 12.5px; line-height: 1.5; color: var(--fg-2); }
  .bt-foot { flex: none; padding: 12px 18px max(12px, var(--sab)); border-top: 1px solid var(--line-1); }
  .bt-foot button { width: 100%; height: auto; min-height: 36px; white-space: normal; }
  @media (any-pointer: coarse), (max-width: 599px) { summary { padding: 12px 0; } .bt-foot button, .parts .go { min-height: 44px; } }
</style>
