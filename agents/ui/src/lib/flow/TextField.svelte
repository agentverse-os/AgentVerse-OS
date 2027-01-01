<script module lang="ts">
  /** The letter under the pointer in a text at rest: where the caret goes when the field opens. (Both calls see a scaled world as it is drawn.) null — not over the text. */
  export function letterAt(el: HTMLElement, x: number, y: number): number | null {
    const d = document as Document & { caretPositionFromPoint?: (x: number, y: number) => { offsetNode: Node; offset: number } | null; caretRangeFromPoint?: (x: number, y: number) => Range | null };
    const p = d.caretPositionFromPoint?.(x, y), r = p ? null : d.caretRangeFromPoint?.(x, y), node = p?.offsetNode ?? r?.startContainer, at = p?.offset ?? r?.startOffset ?? 0;
    if (!node || !el.contains(node)) return null; const before = document.createRange(); before.selectNodeContents(el); before.setEnd(node, at); return before.toString().length;
  }
</script>

<!-- The text of a step. On a card: at rest a text cut to five lines; `open` — a field in its place, as wide, as high as the text up to ten lines, with the caret
     at `caret`: the card grows with it, so what stands under it — the engine, the rights — is seen while it is written; the card marks its place (`data-part`,
     `data-text`). On the page of a step: the field alone, four to twelve lines. Every key is the scheme's at once (one step of undo until the field is left).
     What is typed here stands while the field has the focus, whatever another device or the saving does; left, it shows what the scheme has. -->
<script lang="ts">
  import { onDestroy } from 'svelte';
  import { t, locale } from '../i18n';
  import type { Step } from './graph';
  import type { OpenFlow } from './open.svelte';
  import { readWords, type TextPart } from './parts.svelte';
  let { f, s, text, page = false, open = false, caret = null, onclose }: { f: OpenFlow; s: Step; text: TextPart; page?: boolean; open?: boolean; caret?: number | null; onclose?: () => void } = $props();
  const uid = $props.id();
  const id = $derived(s.id), key = $derived(text.key), lined = $derived(key === 'words');
  /** what is typed here, while it is typed; null — what the scheme has */
  let draft = $state<string | null>(null);
  /** what did not fit: a paste the field has cut, phrases that are not kept */
  let over = $state('');
  let el = $state<HTMLTextAreaElement | null>(null);
  const shown = $derived(draft ?? text.value);
  const sizes = typeof CSS !== 'undefined' && !!CSS.supports?.('field-sizing', 'content');
  /** (a browser that cannot size a field by its text) */
  function grow() { const e = el; if (!e || sizes) return; e.style.height = '0'; e.style.height = `${e.scrollHeight + e.offsetHeight - e.clientHeight}px`; }
  const long = () => t('fl.r.too_long', { max: text.max.toLocaleString(locale()) });

  function typed() {
    const v = el!.value; draft = v; grow();
    if (!lined) { over = ''; return f.set(id, { [key]: v }, true); }
    const r = readWords(v); over = r.over ? t('fl.f.wordsMany') : ''; f.set(id, { [key]: r.list }, true);
  }
  /** a paste the field cannot hold is cut by the browser without a word: here is the word */
  function pasted(e: ClipboardEvent) {
    const e_ = el, add = e.clipboardData?.getData('text/plain') ?? ''; if (!e_ || lined) return;
    if (e_.value.length - (e_.selectionEnd - e_.selectionStart) + add.replace(/\r\n?/g, '\n').length > text.max) setTimeout(() => { over = long(); });
  }
  let left = false;
  function done() { if (left) return; left = true; f.seal(); draft = null; if (lined) over = ''; onclose?.(); }
  function blurred() { if (document.activeElement === el) f.seal(); /* the window lost the focus, not the field */ else done(); }
  function keys(e: KeyboardEvent) {
    if (e.isComposing) return;
    // (what is typed is the scheme's already: Escape only leaves the field, and nothing over it hears it)
    if (e.key === 'Escape') { e.preventDefault(); e.stopPropagation(); if (page) el?.blur(); else done(); }
  }
  /** the field of a card has the focus from its first moment, the caret at the letter that was pressed */
  function begin(node: HTMLTextAreaElement) {
    left = false; draft = text.value; const at = caret ?? node.value.length; node.focus({ preventScroll: true }); node.setSelectionRange(at, at); grow();
    return { destroy: gone };
  }
  /** taken away with the focus in it — Escape of the canvas, Back, another layout: a browser need not say so */
  function gone() { if (left || draft === null) return; left = true; draft = null; f.seal(); }
  onDestroy(gone);
</script>

{#if page}
  <label class="fl-l" for={uid}>{text.label}</label>
  <textarea bind:this={el} id={uid} class="fl-tx fl-tx-page" rows="4" maxlength={text.max} placeholder={text.ph} value={shown} data-part={key} aria-describedby={over ? `${uid}-o` : undefined}
    onfocus={() => { left = false; draft = text.value; grow(); }} oninput={typed} onpaste={pasted} onblur={blurred} onkeydown={keys}></textarea>
  {#if over}<p class="hint warn" id="{uid}-o" role="status">{over}</p>{/if}
{:else}
  <div class="fl-t" class:fl-open={open}>
    <!-- (under the open field it keeps the height the card has at rest: opened, nothing gets lower) -->
    <div class="field fl-rest" class:fl-none={!text.value} style="--least: {text.min}" aria-hidden={open ? 'true' : undefined}><span>{text.value || text.ph}</span></div>
    {#if open}
      <div class="fl-tx-over">
        <textarea bind:this={el} use:begin class="fl-tx" style="--least: {text.min}" maxlength={text.max} placeholder={text.ph} value={shown} aria-label={text.label} aria-describedby={over ? `${uid}-o` : undefined}
          oninput={typed} onpaste={pasted} onblur={blurred} onkeydown={keys}></textarea>
        {#if over}<p id="{uid}-o" role="status">{over}</p>{/if}
      </div>
    {/if}
  </div>
{/if}

<style>
  /* ---- on a card: 13 on 18; the text at rest and the field over it have one geometry and one place, so that nothing moves when it opens but what a longer text needs */
  .fl-t { display: grid; grid-template-columns: minmax(0, 1fr); min-width: 0; } .fl-t > * { grid-area: 1 / 1; min-width: 0; }
  .fl-t :is(.fl-rest, .fl-tx) { width: 100%; height: auto; padding: 6px 8px; border-radius: 8px; font-size: 13px; line-height: 18px; }
  .fl-rest { min-height: calc(var(--least) * 18px + 14px); overflow: hidden; border-color: var(--line-1); text-align: left; }
  .fl-rest > span { display: -webkit-box; -webkit-box-orient: vertical; -webkit-line-clamp: 5; line-clamp: 5; overflow: hidden; white-space: pre-wrap; overflow-wrap: anywhere; }
  .fl-rest.fl-none { color: var(--fg-3); }
  .fl-open > .fl-rest { visibility: hidden; }
  .fl-tx-over { z-index: 1; }
  .fl-tx-over .fl-tx { display: block; min-height: calc(var(--least) * 18px + 14px); max-height: calc(10 * 18px + 14px); field-sizing: content; overflow: hidden auto; overscroll-behavior: contain; scrollbar-width: thin; box-shadow: 0 0 0 3px rgb(var(--accent-rgb) / .18); }
  .fl-tx-over > p { margin: 4px 0 0; padding: 4px 8px; font-size: 11.5px; line-height: 16px; color: var(--warn-text); background: var(--bg-2); border: 1px solid var(--line-2); border-radius: 6px; }
  /* ---- on the page: four to twelve lines, then it scrolls (16 px under a finger: app.css) */
  .fl-tx.fl-tx-page { width: 100%; min-height: calc(4lh + 18px); max-height: calc(12lh + 18px); field-sizing: content; font-size: 14px; line-height: 1.45; overflow-wrap: anywhere; }
</style>
