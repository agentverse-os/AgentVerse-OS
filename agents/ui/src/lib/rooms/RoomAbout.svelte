<!-- "Instructions for all": one text for every bot of the room, read and changed in its place. Typed and not saved it stays — closed, over a reload —, and the row
     says that the bots do not see it. Where another device has changed them meanwhile both texts stand here, his and the present one, and he saves knowing that.
     Enter is a new line, as in every field of the app that has several; Ctrl+Enter saves. -->
<script lang="ts">
  import { tick, untrack } from 'svelte';
  import { t } from '../i18n';
  import { holdPresses } from '../flowsLite';
  import { edits, editOf, inSight } from './edit.svelte';
  import type { OpenRoom } from './open.svelte';
  let { r }: { r: OpenRoom } = $props();
  const uid = $props.id(), e = $derived(editOf(r)), can = $derived(!!r.shown && r.shown.problem !== 'workspace_gone');
  let ta = $state<HTMLTextAreaElement | null>(null), row = $state<HTMLButtonElement | null>(null);
  function grow() { if (!ta) return; ta.style.height = 'auto'; ta.style.height = `${Math.min(Math.max(110, window.innerHeight * 0.45), ta.scrollHeight + ta.offsetHeight - ta.clientHeight)}px`; }
  $effect(() => { void e.text; if (ta) void tick().then(grow); });
  $effect(() => { const el = ta; if (el) untrack(() => { el.focus({ preventScroll: true }); el.setSelectionRange(el.value.length, el.value.length); }); });
  // (the present text comes between the field and the buttons while he is at them: for half a second they are not pressed)
  $effect(() => { if (e.open && e.other) untrack(() => holdPresses()); });
  const back = () => void tick().then(() => row?.focus({ preventScroll: true }));
  function save() { void e.save(); if (!e.open) back(); }
  function leave() { e.cancel(); back(); }
  function keys(x: KeyboardEvent) {
    if (x.isComposing) return; if (x.key === 'Escape') { x.preventDefault(); x.stopPropagation(); leave(); } else if (x.key === 'Enter' && (x.ctrlKey || x.metaKey)) { x.preventDefault(); if (!e.over) save(); }
  }
  /** (the text itself is pressed too — not where a press ends a selection in it) */
  function press() { if (can && getSelection()?.isCollapsed !== false) e.begin(); }
</script>

{#if edits()}
  {#if e.open}
    <form class="rs-limit" class:rs-both={e.other} data-about-form use:inSight onsubmit={(x) => { x.preventDefault(); save(); }}>
      <label for="{uid}-a">{t('rm.m.about')}</label>
      <textarea bind:this={ta} bind:value={() => e.text, (v) => e.type(v)} id="{uid}-a" rows="5" aria-invalid={e.over ? 'true' : undefined} aria-describedby="{uid}-h" onkeydown={keys}></textarea>
      {#if e.other}<div class="rs-now" id="{uid}-h" data-about-now><b>{t('rm.m.aboutNow')}</b><p class="rs-about">{r.about || t('rm.m.none')}</p></div>{:else}<p class="rs-hint" id="{uid}-h">{t('rm.m.aboutHint')}</p>{/if}
      {#if e.over}<p class="rs-no" role="status" data-over>{t('rm.m.over', { n: e.over })}</p>{:else if e.no}<p class="rs-no" role="alert">{e.no}</p>{/if}
      <span class="rs-acts"><button class="sm primary" disabled={e.over > 0}>{t('common.save')}</button><button class="sm" type="button" onclick={leave}>{t('rt.cancel')}</button></span>
    </form>
  {:else if e.unsaved}<button class="ghost rs-row left" data-about="left" bind:this={row} disabled={!can} onclick={() => e.begin()}><span>{t('rm.m.about')}</span><b>{t('rm.m.unsaved')}</b><small>{t('rm.m.unseen')}</small></button>
  {:else}
    <button class="ghost rs-row" data-about bind:this={row} disabled={!can} onclick={() => e.begin()}><span>{t('rm.m.about')}</span><b>{t(r.told ? 'rm.m.change' : 'rm.m.none')}</b></button>
    <!-- svelte-ignore a11y_click_events_have_key_events, a11y_no_noninteractive_element_interactions (the row over the text is what the keyboard presses) -->
    {#if r.told}<p class="rs-about" data-about-text onclick={press}><span>{r.told}</span></p>{/if}
  {/if}
{/if}
