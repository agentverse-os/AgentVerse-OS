<!-- A memory entry as an item: an entry the sleep made only from workers' or the system's diary lines is stored as
     `2026-11-30: (worker) text`; the panel shows the marker as a quiet chip "from a worker" with what it means. The editor
     of the memory keeps the file's own text. -->
<script lang="ts">
  import { t } from './i18n';
  import { workerEntry } from './botPanel';
  /** `chip` — the chip alone, after a sentence that quotes such an entry */
  let { text = '', chip = false }: { text?: string; chip?: boolean } = $props();
  const w = $derived(workerEntry(text));
</script>

{#snippet mark()}<span class="wchip" title={t('bp.fromWorkerHint')}>{t('bp.fromWorker')}<span class="vh"> — {t('bp.fromWorkerHint')}</span></span>{/snippet}
{#if chip}{@render mark()}{:else if w}{w.head}<span class="wchip" title={t('bp.fromWorkerHint')}>{t('bp.fromWorker')}<span class="vh"> — {t('bp.fromWorkerHint')}</span></span> {w.rest}{:else}{text || ' '}{/if}

<style>
  .wchip { display: inline-block; margin: 0 2px; padding: 0 6px; border-radius: 999px; border: 1px solid var(--line-2); background: var(--bg-3); color: var(--fg-3); font-family: var(--font, inherit); font-size: 10px; line-height: 1.5; vertical-align: 1px; white-space: nowrap; cursor: help; }
  .vh { position: absolute; width: 1px; height: 1px; overflow: hidden; clip-path: inset(50%); white-space: nowrap; }
</style>
