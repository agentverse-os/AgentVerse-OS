<!-- A worker's own copy of the repository (botCopies.ts): "copy bot/pilot/fix-auth-3f2a"
     — its branch and whether it holds changes not committed, as the Git panel's route says now; under it, a group of its own, what the bot was told of it last with
     the time of that answer — "as the bot was told at 14:05: 2 commits ahead · the main one has moved on", its work in the main copy already, whether the bot may
     remove it; "the copy is gone" once it is removed. Merging it is the owner's, in the Git panel — said only when there is something to merge (not when its work is
     in the main copy already or the bot may remove it): the press opens the worker's conversation on its Git tab — the panel of that very copy (`here`: the strip of
     that conversation — its own tab only). On "Work" under a worker's line and in the strip of its conversation. The press is named with the worker it opens ("Open
     in the Git panel: fix-auth": a screen reader tells one from another). With a service that names `bot_copies` and an adapter that looks at the copies, what the
     copy holds is the adapter's own look (`GET /bots/{id}/copies`) — the same whatever the bot's engine and whatever its feed has shown here: said as of now, with
     no "as the bot was told"; the workspace stopped or the read failed — the last look with its time, "at 14:05: …", or "no data". The route answers 502 — a core of
     before, or an adapter that did not answer — the way of before, the Git panel's list and what the bot was told; the route is asked again in five minutes. -->
<script lang="ts">
  import type { SessionInfo } from './api';
  import { data, ui, whenWords } from './state.svelte';
  import { copyAt } from './botCopies';
  import { workersSig } from './botProgress';
  import { oneLine } from './botWorkers';
  import { around } from './botPanel';
  import { t, tn } from './i18n';
  import Icon from './Icon.svelte';
  let { w, bot, project, here = false }: { w: SessionInfo; bot: string; project: string; here?: boolean } = $props();
  const at = $derived(copyAt(w.cwd));
  const up = $derived(data.project(project)?.status === 'running' && data.project(project)?.reachable !== false);
  // the Git panel's list of the repository's worktrees: wanted while the copy is shown and its workspace runs — read when it is
  // shown, when its worker's record changes, else once a minute, by the app's one timer (state.svelte.ts `wantWorktrees`;
  // everything is read before the conditions: Svelte 5.57 keeps what an effect's last run read)
  const main = $derived(at?.main ?? null);
  const wsig = $derived(workersSig([w]));
  /** its directory (a string: a frame that brings its record anew with the same one changes nothing here) */
  const cwd = $derived(w.cwd ?? '');
  // (where the route of the bot's copies is read — a service and an adapter that know it — the adapter's own look says it all, read
  // when the copy is shown and when its worker's record changes; the Git panel's list is not read for it then)
  const routed = $derived(data.copiesRouted(project));
  // (the route answered 502 — a core of before, or an adapter that did not answer: the way of before, the Git panel's list and what the bot
  // was told; the route is still wanted — asked again in five minutes, at once when the adapter's levels change)
  const unrouted = $derived(routed && data.copiesUnrouted(bot, project));
  $effect(() => {
    const m = main; const u = up; const p = project; const s = wsig; const r = routed; const n = unrouted; const b = bot; const d = cwd;
    if (!m || !u) return;
    if (!r) return data.wantWorktrees(p, m, s);
    // (its directory before its record: the copies are read again when it changes its state or its directory — what it writes in a turn,
    // once a minute at most)
    const off = data.wantCopies(b, p, `${d}|${s}`);
    if (!n) return off;
    const wt = data.wantWorktrees(p, m, s);
    return () => { off(); wt(); };
  });
  const v = $derived.by(() => { const a = at; const b = bot; const p = project; return a ? data.copyShown({ id: b, workspace: p }, a) : null; });
  const head = $derived(around('wc.copy', {}));
  /** what the bot was told of the copy, as parts; changes not committed only when the Git panel's route did not say it now */
  const said = $derived.by(() => {
    const s = v?.said; const dirty = v?.dirty;
    if (!s || v?.gone) return [] as string[];
    const parts: string[] = [];
    if (s.ahead) parts.push(tn('wc.ahead', s.ahead));
    if (dirty == null && s.uncommitted) parts.push(t('wc.dirty'));
    if (s.mainAhead) parts.push(t('wc.mainAhead'));
    if (s.inMain) parts.push(t('wc.inMain'));
    if (s.removable) parts.push(t('wc.removable'));
    return parts;
  });
  /** something to merge: changes not committed now, or nothing the bot was told says its work is in the main copy already or that
   *  it may remove it */
  const merge = $derived.by(() => { const vv = v; const s = vv?.said; return !!vv && !vv.gone && (vv.dirty === true || !(s?.inMain || s?.removable === true)); });
  function openGit() { ui.openPane(project, w.id, 'git', here ? undefined : bot); }
</script>

{#if at && v}
  <span class="wcopy" class:here data-worker-copy={at.name} data-copy-gone={v.gone ? 'true' : undefined}>
    <span class="cl">
      <span class="f" data-copy="branch"><Icon name="git" size="s" />{head[0]}<span class="br">{v.branch}</span>{head[1]}</span>
      {#if v.gone}<span class="f gone" data-copy="gone">{t('wc.gone')}</span>
      {:else if v.dirty}<span class="f" data-copy="dirty">{t('wc.dirty')}</span>{/if}
    </span>
    <!-- (by the adapter's look of now — no time; by its last look — "at 14:05:"; by what the bot was told — "as the bot was told at
    14:05:") -->
    {#if said.length}<span class="said" data-copy="said" data-copy-by={v.by ?? undefined}>{#if v.by !== 'look'}<span class="as" data-copy-at>{whenWords(v.by === 'kept' ? 'wc.asOf' : 'wc.byBot', v.said!.at)}</span>{' '}{/if}{said.join(' · ')}</span>{/if}
    {#if v.none}<span class="said" data-copy="nodata">{t('wc.noData')}</span>{/if}
    {#if !v.gone}<span class="merge">{#if merge}<span class="mw">{t('wc.merge')}</span>{/if}<button type="button" class="xs ghost git" data-open-git={w.id} aria-label={t('wc.openGitOf', { title: oneLine(w.label || w.title, 60) || v.branch })} onclick={openGit}><Icon name="git" size="s" /> {t('wc.openGit')}</button></span>{/if}
  </span>
{/if}

<style>
  .wcopy { display: flex; flex-direction: column; gap: 2px; min-width: 0; font-size: 11.5px; line-height: 1.45; color: var(--fg-3); }
  .wcopy.here { font-size: 12px; }
  .cl { min-width: 0; overflow-wrap: anywhere; }
  .f + .f::before { content: '\00a0· '; color: var(--fg-3); }
  .f :global(svg) { vertical-align: -2px; margin-right: 4px; color: var(--fg-3); }
  /* a branch is git's name: monospace, its own colour */
  .br { font-family: var(--mono); font-size: .95em; color: var(--fg-2); }
  /* what the bot was told: a group of its own under what the Git panel says now, its time first */
  .said { min-width: 0; overflow-wrap: anywhere; color: var(--fg-3); }
  .as { color: var(--fg-3); white-space: nowrap; }
  .gone { color: var(--warn-text, var(--warn)); }
  .merge { display: flex; flex-wrap: wrap; align-items: center; column-gap: 8px; row-gap: 2px; min-width: 0; }
  .mw { min-width: 0; overflow-wrap: anywhere; }
  .git { flex: none; height: auto; min-height: 24px; padding: 1px 8px; gap: 4px; color: var(--accent); }
  .git:hover { background: var(--accent-soft); color: var(--accent); }
  /* a finger, or a window as narrow as a phone: 44 px under the press (the one rule of the presses) */
  @media (any-pointer: coarse), (max-width: 599px) { .git { min-height: 44px; } .wcopy { font-size: 12.5px; } }
</style>
