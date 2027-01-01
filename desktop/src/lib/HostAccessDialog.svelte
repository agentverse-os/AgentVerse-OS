<script lang="ts">
  // The owner's consent to host access: what the app asks beyond an ordinary container, `danger` first, one calm paragraph, a
  // checkbox when the app would get control of the whole server. "Cancel" has the focus, Escape cancels, Tab stays inside;
  // Enter confirms only when the confirm button itself has the focus. The consent replaces the app's accepted set with what was
  // accepted before plus the shown keys (consent.svelte.ts repeats the refused call afterwards).
  import { api } from './api';
  import type { ConsentReq } from './consent.svelte';
  import { levelOf, detailOf, textOf, withKeys } from './hostAccess';
  import { fade } from 'svelte/transition';
  import { onMount } from 'svelte';
  import { t } from './i18n.svelte';
  let { req }: { req: ConsentReq } = $props();
  const uid = `hacc-${Math.random().toString(36).slice(2, 8)}`;
  const danger = $derived(req.items.some(i => levelOf(i) === 'danger'));
  let understood = $state(false);
  let busy = $state(false);
  let err = $state('');
  let box = $state<HTMLElement | null>(null);
  let cancelBtn = $state<HTMLButtonElement | null>(null);
  // the element that had the focus when the dialog opened (the button that opened it) gets it back when it closes
  const opener = typeof document !== 'undefined' ? (document.activeElement as HTMLElement | null) : null;
  onMount(() => {
    cancelBtn?.focus();
    return () => { if (opener?.isConnected && !(opener as HTMLButtonElement).disabled) opener.focus(); };
  });
  async function confirm() {
    if (busy || (danger && !understood)) return;
    busy = true; err = '';
    try { req.done(await api.setHostAccess(req.name, withKeys(req.accepted, req.items))); }
    catch (e) { err = e instanceof Error ? e.message : String(e); busy = false; }
  }
  const cancel = () => { if (!busy) req.done(null); };
  function key(e: KeyboardEvent) {
    if (e.key === 'Escape') { e.preventDefault(); e.stopPropagation(); cancel(); return; }
    if (e.key !== 'Tab' || !box) return;
    const list = [...box.querySelectorAll<HTMLElement>('button, input, [href], [tabindex]:not([tabindex="-1"])')].filter(el => !(el as HTMLButtonElement).disabled && el.offsetParent !== null);
    if (!list.length) return;
    const first = list[0], last = list[list.length - 1];
    if (e.shiftKey && (document.activeElement === first || document.activeElement === box)) { e.preventDefault(); last.focus(); }
    else if (!e.shiftKey && document.activeElement === last) { e.preventDefault(); first.focus(); }
  }
  const confirmLabel = $derived(req.mode === 'install' ? t('hostAccess.dialog.install') : req.mode === 'keep' ? t('hostAccess.dialog.keep') : t('hostAccess.dialog.apply'));
</script>

<div class="overlay hacc-overlay" transition:fade={{ duration: 120 }}>
  <div class="dlg" role="dialog" aria-modal="true" aria-labelledby="{uid}-t" aria-describedby="{uid}-p" tabindex="-1" bind:this={box} onkeydown={key}>
    <h3 id="{uid}-t">{t('hostAccess.dialog.title', { title: req.title })}</h3>
    <div class="scroll">
      <ul class="items">
        {#each req.items as i (i.key)}
          {@const lvl = levelOf(i)}
          <li class="item" data-key={i.key} data-level={lvl}>
            <span class="lvl {lvl}" role="img" aria-label={lvl === 'danger' ? t('hostAccess.badge.danger') : lvl === 'warn' ? t('hostAccess.badge.warn') : t('hostAccess.level.info')}></span>
            <span class="what">{textOf(i)}{#if i.detail}{' '}<code class="detail">{detailOf(i)}</code>{/if}</span>
          </li>
        {/each}
      </ul>
      <p id="{uid}-p" class="muted text">{t('hostAccess.dialog.text')}</p>
      {#if danger}<label class="ack"><input type="checkbox" bind:checked={understood} disabled={busy} /><span>{t('hostAccess.dialog.ack')}</span></label>{/if}
      {#if err}<div class="small err">{err}</div>{/if}
    </div>
    <div class="row btns">
      <button class={danger ? 'danger confirm' : 'primary confirm'} disabled={busy || (danger && !understood)} onclick={confirm}>{#if busy}<span class="spin"></span> {t('hostAccess.dialog.saving')}{:else}{confirmLabel}{/if}</button>
      <button class="cancel" bind:this={cancelBtn} disabled={busy} onclick={cancel}>{t('common.cancel')}</button>
    </div>
  </div>
</div>

<style>
  /* the frame of the neighbouring dialogs (InstallDialog, RemoveDialog); the list scrolls inside, the buttons stay in view */
  .overlay { position: fixed; inset: 0; z-index: 6; background: rgb(0 0 0 / .45); display: flex; align-items: center; justify-content: center; padding: 12px; box-sizing: border-box; }
  .dlg { background: var(--panel); border: 1px solid var(--line); border-radius: var(--r); box-shadow: var(--shadow); padding: 16px; width: min(560px, 100%); max-height: 100%; box-sizing: border-box; display: flex; flex-direction: column; gap: 10px; min-width: 0; outline: 0; }
  .scroll { display: flex; flex-direction: column; gap: 10px; overflow: auto; min-height: 0; overflow-wrap: anywhere; }
  h3 { margin: 0; overflow-wrap: anywhere; }
  .items { list-style: none; margin: 0; padding: 0; display: flex; flex-direction: column; gap: 6px; }
  .item { display: flex; gap: 8px; align-items: baseline; min-width: 0; line-height: 1.4; }
  .what { min-width: 0; overflow-wrap: anywhere; }
  .detail { word-break: break-all; }
  .lvl { flex: none; width: 8px; height: 8px; border-radius: 50%; background: currentColor; color: var(--muted); transform: translateY(-1px); }
  .lvl.danger { color: var(--bad); } .lvl.warn { color: var(--warn); }
  .text { margin: 0; line-height: 1.4; }
  .ack { display: flex; gap: 8px; align-items: flex-start; cursor: pointer; line-height: 1.4; }
  .ack input { flex: none; margin-top: 3px; }
  .err { color: var(--bad); font-size: .8rem; }
  .small { font-size: .8rem; }
  .btns { flex: none; }
  /* a phone or a narrow window: the dialog sits at the bottom, the buttons take the whole width — one thumb reaches them */
  @container win (max-width: 520px) {
    .overlay { align-items: flex-end; padding: 8px; }
    .btns { flex-direction: column; align-items: stretch; }
    .btns button { min-height: 44px; width: 100%; }
  }
</style>
