<script lang="ts">
  import { toasts } from '../toast.svelte';
  import { t as say } from '../i18n';
  import Icon from '../Icon.svelte';
  // a tabletop (app.css): the stack is no higher than the lower half and scrolls in itself — a new message comes into sight at its end
  // (elsewhere the stack does not scroll, and this does nothing)
  let box = $state<HTMLDivElement | null>(null);
  $effect(() => { void toasts.list.length; const b = box; if (b) requestAnimationFrame(() => { if (b.scrollHeight > b.clientHeight + 1) b.scrollTop = b.scrollHeight; }); });
  // a press on a message puts it away: on a phone it may lie on the last button of a page. Not a press on its own button, not the end of a selection of its words, not one that waits for the owner: that has a cross
  $effect(() => { const b = box; if (!b) return; const away = (e: MouseEvent) => { const at = e.target as Element, id = (at.closest('.toast') as HTMLElement | null)?.dataset.toast; const t = id && !at.closest('button, a') && !getSelection()?.toString() ? toasts.list.find((x) => x.id === Number(id)) : null; if (t && !t.stay) toasts.drop(t.id); }; b.addEventListener('click', away); return () => b.removeEventListener('click', away); });
</script>

<div class="toasts" bind:this={box} aria-live="polite">
  {#each toasts.list as t (t.id)}
    <div class="toast {t.kind}" data-toast={t.id}><span class="ic"><Icon name={t.kind === 'bad' ? 'x' : t.kind === 'info' ? 'info' : 'check'} size="s" /></span><span>{t.text}</span>{#if t.action}{@const a = t.action}<button type="button" class="sm toast-act" onclick={() => { toasts.drop(t.id); a.run(); }}>{a.label}</button>{/if}{#if t.stay}<button type="button" class="icon xs ghost toast-x" aria-label={say('common.close')} title={say('common.close')} onclick={() => toasts.drop(t.id)}><Icon name="x" size="s" /></button>{/if}</div>
  {/each}
</div>
