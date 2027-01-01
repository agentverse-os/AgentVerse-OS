<!-- A folder of a workspace: a path inside its home — typed, or chosen in a list that unfolds under the field (a menu would open under a window). What is typed
     counts when the field is left: a path that leaves the home is not taken, one that is not there is only said — the agent makes it. A workspace that does not run
     cannot be looked into. -->
<script lang="ts">
  import { tick, untrack } from 'svelte';
  import Icon from '../Icon.svelte';
  import { api } from '../api';
  import { t } from '../i18n';
  import { data } from '../state.svelte';
  import { SIZE } from '../flowsLite';
  let { ws, value, onchange, bare = false }: { ws: string; value: string; onchange: (dir: string) => void; /** the caller has said what it is: no label is seen */ bare?: boolean } = $props();
  const uid = $props.id();
  const up = $derived(data.project(ws)?.status === 'running');

  /** as the service takes it (agents/src/routines.rs `clean_place`); null — not a path inside the workspace */
  function clean(s: string): string | null {
    const p = s.trim().replace(/^\/+|\/+$/g, '').trim(); if (!p) return '';
    return p.startsWith('~') || p.split('/').some((c) => c === '..' || c === '') || /[\u0000-\u001f\u007f-\u009f\\]/.test(p) || [...p].length > SIZE.dir ? null : p;
  }
  // svelte-ignore state_referenced_locally
  let text = $state(value), bad = $state(false), none = $state(false);
  // (what another device wrote comes into the field while nothing is typed in it)
  let was = untrack(() => value); $effect(() => { const v = value; untrack(() => { if (v !== was) { was = v; if (document.activeElement !== field) { text = v; bad = false; } } }); });
  let field = $state<HTMLInputElement | null>(null);
  function commit() { const p = clean(text); bad = p === null; if (p === null) return; text = p; if (p !== was) { was = p; onchange(p); } }

  // ---- is it there: asked once the field is left, of a workspace that runs
  let turn = 0;
  $effect(() => { const w = ws, p = value, run = up; untrack(() => { const n = ++turn; none = false; if (!run || !p) return; api.fsList(w, `~/${p}`).catch((e: { status?: number }) => { if (n === turn) none = e?.status === 404; }); }); });

  // ---- the list
  let open = $state(false), at = $state(''), dirs = $state.raw<string[] | null>(null), said = $state(''), look = 0;
  async function go(p: string) {
    const n = ++look; said = '';
    try { const l = await api.fsList(ws, p ? `~/${p}` : '~'); if (n !== look) return; at = p; dirs = [...new Set(l.entries.filter((e) => e.kind === 'dir' && !e.name.startsWith('.')).map((e) => e.name))].sort((a, b) => a.localeCompare(b)); }
    // (a folder that is not there yet: the home is shown in its place)
    catch (e) { if (n !== look) return; if (p && (e as { status?: number })?.status === 404) return go(''); dirs = null; said = e instanceof Error ? e.message : String(e); }
  }
  let list = $state<HTMLElement | null>(null);
  async function toggle() { open = !open; if (open) { dirs = null; await go(clean(text) ?? ''); await tick(); list?.scrollIntoView({ block: 'nearest' }); } }
  async function into(p: string) { await go(p); await tick(); list?.querySelector<HTMLElement>('button:not(:disabled)')?.focus({ preventScroll: true }); if (list) list.scrollTop = 0; }
  function take() { open = false; text = at; commit(); field?.focus({ preventScroll: true }); }
  $effect(() => { void ws; untrack(() => { open = false; dirs = null; look++; }); });
</script>

<div class="fl-f" data-flow-dir>
  {#if !bare}<label for="{uid}-dir">{t('fl.d.dir')}</label>{/if}
  <div class="fl-dir"><input id="{uid}-dir" class="mono" type="text" placeholder={t('fl.d.ph')} autocomplete="off" autocapitalize="off" spellcheck="false" enterkeyhint="done" maxlength={SIZE.dir} aria-label={bare ? t('fl.d.dir') : undefined} aria-invalid={bad || undefined} aria-describedby="{uid}-hint" bind:value={text} bind:this={field} oninput={() => { bad = false; }} onblur={commit} onkeydown={(e) => { if (e.key === 'Enter') { e.preventDefault(); commit(); } }} />
    <button type="button" data-flow-pick aria-expanded={open} aria-controls="{uid}-list" disabled={!up} onclick={() => void toggle()}><Icon name="folder" size="s" />{t('fl.d.pick')}</button></div>
  {#if open}
    <div class="fl-dirs" id="{uid}-list" bind:this={list} role="group" aria-label={t('fl.d.dir')}>
      <div class="fl-dirs-h"><span class="mono" title={at || t('fl.d.home')}>{at || t('fl.d.home')}</span><button type="button" class="sm primary" data-flow-take disabled={!dirs} onclick={take}>{t('fl.d.here')}</button></div>
      {#if at}<button type="button" class="ghost fl-row" data-flow-up onclick={() => void into(at.split('/').slice(0, -1).join('/'))}><Icon name="cornerUp" size="s" />{t('fl.d.up')}</button>{/if}
      {#if said}<p class="hint bad" role="alert">{said}</p>
      {:else if !dirs}<p class="hint" role="status">{t('common.loading')}</p>
      {:else}
        {#each dirs as d (d)}<button type="button" class="ghost fl-row" data-folder={d} onclick={() => void into(at ? `${at}/${d}` : d)}><Icon name="folder" size="s" /><span class="mono">{d}</span><Icon name="chevR" size="s" /></button>{/each}
        {#if !dirs.length}<p class="hint">{t('fl.d.empty')}</p>{/if}
      {/if}
    </div>
  {/if}
  <p class="hint" class:bad id="{uid}-hint" role={bad ? 'alert' : undefined}>{bad ? t('fl.d.bad') : none ? t('fl.d.none') : t('fl.d.hint')}</p>
</div>

<style>
  .fl-dir { display: flex; gap: 8px; } .fl-dir > input { flex: 1 1 0; min-width: 0; } .fl-dir > button { flex: none; }
  .fl-dirs { max-height: 220px; overflow: hidden auto; overscroll-behavior: contain; border: 1px solid var(--line-2); border-radius: var(--r-2); background: var(--bg-4); }
  .fl-dirs-h { position: sticky; top: 0; z-index: 1; display: flex; align-items: center; gap: 8px; min-height: 44px; padding: 4px 6px 4px 12px; background: var(--bg-3); border-bottom: 1px solid var(--line-1); } .fl-dirs-h > span { flex: 1; min-width: 0; overflow: hidden; text-overflow: ellipsis; white-space: nowrap; } .fl-dirs-h > button { flex: none; }
  .fl-dirs > .hint { margin: 0; padding: 10px 12px; font-size: 12.5px; color: var(--fg-3); } .fl-dirs > .hint.bad { color: var(--bad-text); overflow-wrap: anywhere; }
  .fl-dirs .fl-row { border-radius: 0; } .fl-dirs .fl-row > span { flex: 1; min-width: 0; } .fl-dirs .fl-row > :global(svg) { flex: none; color: var(--fg-3); }
</style>
