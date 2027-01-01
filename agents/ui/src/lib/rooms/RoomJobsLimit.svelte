<!-- "Day limit" of the room where its schedule is: under the list — that limit is what holds the runs. The same row as in the panel, changed in place
     (RoomMembers.svelte). A form only says how much it is: a field with a "Save" of its own beside the one of the form was taken for the limit of that one message,
     and lost with the wrong button. -->
<script lang="ts">
  import { tick } from 'svelte';
  import { locale, t } from '../i18n';
  import { limitSays } from './jobsSay';
  import type { OpenRoom } from './open.svelte';
  let { r }: { r: OpenRoom } = $props();
  const uid = $props.id(), MOST = 100_000, today = $derived(r.live?.today ?? null);
  let editing = $state(false), typed = $state(''), no = $state(''), busy = $state(false), field = $state<HTMLInputElement | null>(null), row = $state<HTMLElement | null>(null), box = $state<HTMLElement | null>(null);
  /** what is typed as dollars: a comma is a point, two places at most; null — it is no sum the service takes */
  const sum = $derived.by((): number | null => { const s = String(typed).trim().replace(',', '.'); return /^\d{1,6}(\.\d{0,2})?$/.test(s) && Number(s) <= MOST ? Number(s) : null; });
  // (it stands at the end of the list, and the keyboard comes over it: its own buttons are to be seen, whenever the room for them changes)
  $effect(() => { const el = box, list = el?.parentElement; if (!el || !list) return; const ro = new ResizeObserver(() => el.scrollIntoView({ block: 'nearest' })); ro.observe(list); return () => ro.disconnect(); });
  function edit() { typed = today?.limit_usd ? String(today.limit_usd).replace('.', locale().startsWith('en') ? '.' : ',') : ''; no = ''; editing = true; void tick().then(() => { field?.focus(); field?.select(); }); }
  const shut = () => { editing = false; void tick().then(() => row?.focus({ preventScroll: true })); };
  async function limit(v: number | null) { if (busy) return; if (v === null) { no = t('rm.m.range', { max: MOST.toLocaleString(locale()) }); field?.focus(); return; } busy = true; no = ''; const said = await r.save({ day_usd: v }); busy = false; if (said) no = said; else shut(); }
  function keys(e: KeyboardEvent) { if (e.isComposing) return; if (e.key === 'Escape') { e.preventDefault(); e.stopPropagation(); shut(); } else if (e.key === 'Enter') { e.preventDefault(); if (String(typed).trim()) void limit(sum); } }
</script>

{#if today}
  {#if editing}
    <div class="rs-limit rj-limit" bind:this={box}>
      <label for="{uid}-l">{t('rm.m.limit')}</label>
      <span class="money"><i>$</i><input bind:this={field} bind:value={typed} id="{uid}-l" inputmode="decimal" autocomplete="off" enterkeyhint="done" aria-invalid={no ? 'true' : undefined} onkeydown={keys} /></span>
      <span class="rs-acts"><button class="sm primary" type="button" disabled={busy || !String(typed).trim()} onclick={() => void limit(sum)}>{t('common.save')}</button><button class="sm" type="button" disabled={busy} onclick={() => void limit(0)}>{t('rm.m.noLimit')}</button></span>
      {#if no}<p class="rs-no" role="alert">{no}</p>{/if}
    </div>
  {:else}<button class="ghost rs-row rj-limit" type="button" data-jobs-limit bind:this={row} disabled={!!r.shown?.problem} onclick={edit}><span>{t('rm.m.limit')}</span><b>{limitSays(today)}</b></button>{/if}
{/if}
