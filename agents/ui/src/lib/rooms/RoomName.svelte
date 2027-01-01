<!-- The name of the room, at the top of its panel: read, and changed in its place. Saved it stands in the head and in the list at once; refused — the field is
     open again, with what he has typed and why. -->
<script lang="ts">
  import { tick, untrack } from 'svelte';
  import { t } from '../i18n';
  import { edits, editOf, inSight } from './edit.svelte';
  import type { OpenRoom } from './open.svelte';
  let { r }: { r: OpenRoom } = $props();
  const uid = $props.id(), e = $derived(editOf(r)), room = $derived(r.shown);
  let field = $state<HTMLInputElement | null>(null), row = $state<HTMLButtonElement | null>(null);
  $effect(() => { const el = field; if (el) untrack(() => { el.focus({ preventScroll: true }); el.setSelectionRange(el.value.length, el.value.length); }); });
  /** the field has gone: whoever works by the keys is where he pressed */
  const back = () => void tick().then(() => row?.focus({ preventScroll: true }));
  function save() { if (e.nameOver) return; void e.saveName(); back(); }
  function leave() { e.naming = false; back(); }
</script>

{#if edits()}
  {#if e.naming}
    <form class="rs-limit" data-rename-form use:inSight onsubmit={(x) => { x.preventDefault(); save(); }}>
      <label for="{uid}-n">{t('rm.m.name')}</label>
      <input bind:this={field} bind:value={e.name} id="{uid}-n" type="text" autocomplete="off" enterkeyhint="done" aria-invalid={e.nameNo || e.nameOver ? 'true' : undefined} oninput={() => (e.nameNo = '')} onkeydown={(x) => { if (x.key === 'Escape') { x.preventDefault(); x.stopPropagation(); leave(); } }} />
      <span class="rs-acts"><button class="sm primary" disabled={!e.name.trim() || e.nameOver > 0}>{t('common.save')}</button><button class="sm" type="button" onclick={leave}>{t('rt.cancel')}</button></span>
      {#if e.nameOver}<p class="rs-no" role="status" data-name-over>{t('rm.m.over', { n: e.nameOver })}</p>{:else if e.nameNo}<p class="rs-no" role="alert">{e.nameNo}</p>{/if}
    </form>
  {:else}<button class="ghost rs-row" data-rename bind:this={row} disabled={!room || room.problem === 'workspace_gone'} onclick={() => e.rename()}><span>{t('rm.m.name')}</span><b>{room?.name}</b></button>{/if}
{/if}
