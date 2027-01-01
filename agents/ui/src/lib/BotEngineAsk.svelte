<!-- "Switch … to …?": the engine picked in the bot's main chat is the engine of the whole bot — its new chats and its jobs too —, so it is asked first, on a
     phone as on a computer (there a sheet at the bottom, as the window of the models it comes after). Drawn beside the app, as the window of a name: a box fixed
     inside the composer would stand by the composer, not by the screen. -->
<script module lang="ts">
  import type { Bot } from './api';
  export interface EngineAsk { bot: Bot; engine: string; model: string; warn: string; go: () => Promise<void> }
</script>
<script lang="ts">
  import { tick } from 'svelte';
  import { engineTitle, msg } from './state.svelte';
  import { dialog } from './ui/dialog';
  import { t } from './i18n';
  import Icon from './Icon.svelte';
  let { ask, onclose }: { ask: EngineAsk; onclose: () => void } = $props();
  let busy = $state(false); let error = $state(''); let yes = $state<HTMLButtonElement | undefined>(undefined);
  // (closed only by its answer while that is on its way: "Cancel" would say that nothing was changed)
  const close = () => { if (!busy) onclose(); };
  // (refused — the words stand here, and the keyboard is at the press again: the browser took the focus off it while it was off, and Esc is heard in the box alone)
  async function go() { if (busy) return; busy = true; error = ''; try { await ask.go(); busy = false; onclose(); } catch (e) { error = msg(e); busy = false; await tick(); yes?.focus(); } }
</script>
<div class="rename-scrim engine-scrim" role="presentation" onclick={(e) => { if (e.target === e.currentTarget) close(); }}>
  <div class="rename-dlg engine-dlg" use:dialog={close} role="dialog" aria-modal="true" aria-labelledby="engine-ask" tabindex="-1" data-engine-ask={ask.engine}>
    <h3 id="engine-ask">{t('eng.ask.title', { bot: ask.bot.name, engine: engineTitle(ask.engine) })}</h3>
    <p>{t('eng.ask.what', { engine: engineTitle(ask.engine), model: ask.model })}</p>
    <p class="muted sm">{t('eng.ask.stays')}</p>
    {#if ask.warn}<p class="warn" data-engine-warn><Icon name="alert" size="s" /> <span>{ask.warn}</span></p>{/if}
    {#if error}<p class="err" role="alert">{error}</p>{/if}
    <div class="rename-acts"><span class="sp"></span><button type="button" class="sm" disabled={busy} onclick={close}>{t('rt.cancel')}</button><button type="button" class="sm primary" data-engine-yes bind:this={yes} disabled={busy} onclick={go}>{t('eng.ask.go')}</button></div>
  </div>
</div>
<style>
  h3 { overflow-wrap: anywhere; } p { line-height: 1.5; } p + p { margin-top: 8px !important; } .rename-acts { margin-top: 12px; }
  .warn { display: flex; align-items: flex-start; gap: 6px; color: var(--warn-text, var(--warn)); } .warn :global(svg) { flex: none; margin-top: 3px; } .warn span { min-width: 0; }
  @media (max-width: 599px) {
    .engine-scrim { place-items: end center; padding: max(16px, var(--sat)) 0 0; }
    .engine-dlg { width: 100%; padding: 18px max(16px, var(--sar)) max(16px, var(--sab)) max(16px, var(--sal)); border-width: 1px 0 0; border-radius: 18px 18px 0 0; }
    .rename-acts button { flex: 1 1 0; } .rename-acts .sp { display: none; }
  }
</style>
