<!-- The switch "wake on a message" of a workspace and the state of its wake: one and the same in the bot's form (for its workspace),
     over a bot's conversation whose workspace is stopped and in the tree of "Work" — a setting of the workspace, kept by the service
     (`GET`/`PUT /workspaces/{ws}/wake`), applied at once. What the tree says of it (its project's `wake`, the frame `workspace_wake`)
     is what it shows; a tree that does not say it — one read. The wake under way, held by a limit, the last one that failed or ran late
     — in words after it. Only while the service names `workspace_wake`. How often a day the host wakes it at most — the service's
     number (`per_day`), or no number. A refusal stays in its words in a live region that is always there; a busy press keeps the
     keyboard's focus. -->
<script lang="ts">
  import { untrack } from 'svelte';
  import { agents } from './api';
  import { t, tn } from './i18n';
  import { data, msg } from './state.svelte';
  import { wakeWords } from './botInbox';
  import { oneLine } from './botWorkers';
  let { ws, compact = false }: { ws: string; compact?: boolean } = $props();
  const on = $derived(data.wakes());
  const w = $derived(data.wakeOf(ws));
  const words = $derived(wakeWords(w));
  // the tree does not say it (a snapshot of a hub put together before the wake): one read
  let asked = '';
  let unread = $state('');
  $effect(() => { const known = !!w; const k = on; const name = ws; if (k && !known && asked !== name) untrack(() => { asked = name; void read(name); }); });
  async function read(name: string) { try { const r = await agents.wakeGet(name); data.putWake(name, r?.wake); unread = ''; } catch (e) { unread = oneLine(msg(e), 300); } }
  let busy = $state(false);
  /** what the last press here came to; `on` — the switch as the words have it: set by the press, or left as it was by a refusal */
  let said = $state<{ text: string; bad: boolean; on: boolean } | null>(null);
  async function flip() {
    if (busy || !w) return;
    const to = !w.on; busy = true; said = null;
    try { const r = await agents.wakeSet(ws, to); data.putWake(ws, r?.wake); said = { text: t(to ? 'wake.setOn' : 'wake.setOff', { ws }), bad: false, on: to }; }
    catch (e) { said = { text: oneLine(msg(e), 300), bad: true, on: !to }; }
    finally { busy = false; }
  }
  // the switch moved, and not by the press these words are of — another of its places on the screen, another device (the frame
  // `workspace_wake`): the words are of a state that is no more, they go
  let seen: boolean | undefined;
  $effect(() => { const cur = w?.on; untrack(() => { if (seen !== undefined && cur !== seen && said && cur !== said.on) said = null; seen = cur; }); });
</script>

{#if on}
  <div class="wsw" class:compact data-wake-switch={ws} data-wake-on={w ? String(w.on) : undefined}>
    <div class="wsw-row">
      <button type="button" class="switch" class:on={!!w?.on} role="switch" aria-checked={!!w?.on} aria-label={t('wake.switchOf', { ws })} aria-disabled={busy || !w || undefined} onclick={flip}></button>
      <span class="wsw-n">{t('wake.switch')}</span>
      {#if words}<span class="wsw-s" data-wake-state={w?.state}>{words}</span>{/if}
    </div>
    {#if !compact && w}<span class="wsw-h" data-wake-hint>{w.on ? t('wake.hintOn', { max: w.perDay ? tn('wake.hintMax', w.perDay) : '' }) : t('wake.hintOff')}</span>{/if}
    {#if unread && !w}<span class="wsw-h" role="status" data-wake-unread>{t('wake.unread', { why: unread })}</span>{/if}
    <div class="live-slot" role="status" data-wake-said>{#if busy}<p class="wsw-said">{t('wake.busy')}</p>{:else if said && !said.bad}<p class="wsw-said">{said.text}</p>{/if}</div>
    <div class="live-slot" role="alert" data-wake-refused>{#if said?.bad}<p class="wsw-said bad">{said.text}</p>{/if}</div>
  </div>
{/if}

<style>
  .wsw { display: flex; flex-direction: column; gap: 3px; min-width: 0; }
  .wsw-row { display: flex; align-items: center; flex-wrap: wrap; gap: 4px 8px; min-width: 0; }
  .wsw-n { font-size: 12.5px; font-weight: 500; color: var(--fg-1); }
  .wsw-s { min-width: 0; font-size: 12px; color: var(--info-text, var(--info)); overflow-wrap: anywhere; }
  .wsw-h { font-size: 12px; line-height: 1.4; color: var(--fg-3); overflow-wrap: anywhere; }
  .wsw-said { margin: 0; font-size: 12px; color: var(--fg-2); overflow-wrap: anywhere; }
  .wsw-said.bad { color: var(--bad); }
  :global(:root[data-scheme="classic"][data-theme="light"]) .wsw-said.bad { color: #b22e2e; }
  .wsw button[aria-disabled="true"] { opacity: .5; cursor: not-allowed; }
</style>
