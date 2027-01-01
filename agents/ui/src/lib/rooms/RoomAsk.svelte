<!-- A question of a room with two named buttons: "Lira: take out of the room?", "Begin anew?", "Delete the room?", a schedule deleted, old files deleted — the look
     of BotEngineAsk.svelte: a sheet at the bottom of a phone, a window elsewhere. It is opened by `askRoom` (ask.ts), beside the app: the app behind it takes no
     press meanwhile, and a box fixed inside the panel would stand by the panel. What was refused is said in it, and it stays; done — it goes. -->
<script module lang="ts">
  /** what it says, line by line; `warn` — a yellow one: whose work is cut off now */
  export type Lines = (string | { warn: string })[];
  /** `lines` — in their order; as a function they are told anew while it stands: what goes on in the room goes on, and the clock begins work there by itself; `yes` — what the second button is called, `bad` — in red: it cannot be brought back; `go` — does it: '' — done, else why not */
  export interface Ask { title: string; lines: Lines | (() => Lines); no?: string; yes: string; bad?: boolean; go: () => string | Promise<string> }
</script>
<script lang="ts">
  import { tick } from 'svelte';
  import Icon from '../Icon.svelte';
  import { t } from '../i18n';
  import { msg } from '../state.svelte';
  import { dialog } from '../ui/dialog';
  let { ask, onclose }: { ask: Ask; /** true — it was done */ onclose: (done: boolean) => void } = $props();
  const uid = $props.id(); let busy = $state(false), no = $state(''), yes = $state<HTMLButtonElement | null>(null);
  // (closed only by its answer while that is on its way: "Cancel" would say that nothing was changed)
  const close = () => { if (!busy) onclose(false); };
  async function go() { if (busy) return; busy = true; no = ''; try { no = await ask.go(); } catch (e) { no = msg(e); } busy = false; if (!no) return onclose(true); await tick(); yes?.focus(); }
</script>

<div class="rename-scrim rm-scrim" role="presentation" onclick={(e) => { if (e.target === e.currentTarget) close(); }}>
  <div class="rename-dlg rm-ask" use:dialog={close} role="dialog" aria-modal="true" aria-labelledby="{uid}-h" aria-busy={busy ? 'true' : undefined} tabindex="-1" data-room-ask>
    <h3 id="{uid}-h">{ask.title}</h3>
    {#each typeof ask.lines === 'function' ? ask.lines() : ask.lines as l, i (i)}{#if typeof l === 'string'}<p>{l}</p>{:else}<p class="warn" data-warn><Icon name="alert" size="s" /><span>{l.warn}</span></p>{/if}{/each}
    {#if no}<p class="err" role="alert">{no}</p>{/if}
    <div class="rename-acts"><span class="sp"></span><button type="button" class="sm" data-no disabled={busy} onclick={close}>{ask.no ?? t('rt.cancel')}</button><button type="button" class="sm {ask.bad ? 'danger' : 'primary'}" data-yes bind:this={yes} disabled={busy} onclick={go}>{ask.yes}</button></div>
  </div>
</div>

<style>
  .err { color: var(--bad-text); }
  @media (max-width: 599px) {
    .rm-scrim { place-items: end center; padding: max(16px, var(--sat)) 0 0; }
    .rm-ask { width: 100%; padding: 18px max(16px, var(--sar)) max(16px, var(--sab)) max(16px, var(--sal)); border-width: 1px 0 0; border-radius: 18px 18px 0 0; }
    .rename-acts button { flex: 1 1 0; } .rename-acts .sp { display: none; }
  }
</style>
