<!-- The row of views of a bot's conversation: the conversation's own tabs — the chat, its files; a worker's CLI, terminal, Git — and after them the bot's views that
     do not stand as panels, after a line when the conversation is a worker's. One tab list: the arrows go through all of it, one tab takes the Tab key (as
     SessionPane's tabs). A row of up to five tabs narrower than 440 px, a longer one narrower than 560 px, names only the selected tab — the others are icons with
     their names for a screen reader, the number of "Work" stays; a phone too. A row that does not fit scrolls sideways with no scroll bar, its buttons keep their
     width, and the selected one is brought into view. Sizes are SessionPane's tabs' (44 px under a finger only where they had it). -->
<script lang="ts">
  import { untrack } from 'svelte';
  import Icon from './Icon.svelte';
  import type { ViewTab } from './botViews';
  let { items, sel, onpick, label, uid, panelOf }: { items: ViewTab[]; sel: string; onpick: (key: string) => void; label: string; uid: string; panelOf: (key: string) => string } = $props();
  let list = $state<HTMLElement | null>(null);
  function key(e: KeyboardEvent, i: number) {
    const n = items.length;
    const next = e.key === 'ArrowRight' ? (i + 1) % n : e.key === 'ArrowLeft' ? (i - 1 + n) % n : e.key === 'Home' ? 0 : e.key === 'End' ? n - 1 : -1;
    if (next < 0) return;
    e.preventDefault(); onpick(items[next].key);
    list?.querySelectorAll<HTMLButtonElement>('[role="tab"]')[next]?.focus();
  }
  // the selected tab in the row's view (a worker's row on a phone has eight): when it changes, when the row is drawn
  $effect(() => {
    const s = sel; void items.length; const el = list; if (!el) return;
    untrack(() => {
      const b = el.querySelector<HTMLElement>(`[data-bot-view="${CSS.escape(s)}"]`); if (!b) return;
      const l = el.getBoundingClientRect(), r = b.getBoundingClientRect();
      if (r.left < l.left) el.scrollLeft -= l.left - r.left + 8; else if (r.right > l.right) el.scrollLeft += r.right - l.right + 8;
    });
  });
</script>

<div class="tab-list" class:few={items.length <= 5} role="tablist" aria-label={label} data-bot-views bind:this={list}>
  {#each items as x, i (x.key)}
    {#if x.sep}<span class="vsep" aria-hidden="true"></span>{/if}
    <button type="button" id="{uid}-{x.key}" class="tab" class:active={sel === x.key} role="tab" data-bot-view={x.key} title={x.name ?? x.label} aria-label={x.name ?? x.label} aria-selected={sel === x.key} aria-controls={panelOf(x.key)} tabindex={sel === x.key ? 0 : -1} onclick={() => onpick(x.key)} onkeydown={(e) => key(e, i)}><Icon name={x.icon} size="s" /><span class="lbl">{x.label}</span>{#if x.waits}<span class="wait" aria-hidden="true" data-tab-waits></span>{:else if x.n}<span class="n" class:news={x.news} aria-hidden="true">{x.n}</span>{/if}{#if x.unsaved}<span class="unsaved" aria-hidden="true" data-unsaved></span>{/if}</button>
  {/each}
</div>

<style>
  .tab-list { display: flex; align-items: center; gap: 1px; flex: 0 1 auto; min-width: 0; max-width: 100%; overflow-x: auto; overflow-y: hidden; scrollbar-width: none; overscroll-behavior-x: contain; }
  .tab-list::-webkit-scrollbar { display: none; }
  .tab { flex: none; display: inline-flex; align-items: center; gap: 5px; height: 24px; padding: 0 8px; border-radius: var(--r-1); border: 0; background: transparent; color: var(--fg-3); font-size: 12px; font-weight: 500; white-space: nowrap; }
  .tab:hover { background: var(--bg-3); color: var(--fg-1); }
  .tab.active { background: var(--bg-3); color: var(--fg-1); box-shadow: inset 0 -2px 0 var(--accent); border-radius: var(--r-1) var(--r-1) 0 0; }
  .n { font-size: 12px; color: var(--fg-3); font-variant-numeric: tabular-nums; }
  .tab.active .n { color: var(--fg-2); }
  /* the chat's messages come while a view covered it; the chat waits for the owner's decision — the warning's colour, seen without the
     words too (a phone's icon) */
  .n.news, .tab.active .n.news { color: var(--accent); font-weight: 650; }
  .wait { flex: none; width: 8px; height: 8px; border-radius: 50%; background: var(--warn); }
  /* "Settings" with what is not saved yet: a dot of the accent, seen without the words too; the words in the tab's name */
  .unsaved { flex: none; width: 7px; height: 7px; border-radius: 50%; background: var(--accent); }
  .vsep { flex: none; align-self: center; width: 1px; height: 16px; margin: 0 4px; background: var(--line-2); }
  /* the row of views is a container (SessionPane's `.tabs.views`, the section's own row): only the selected tab has its words in a row of
     up to five tabs narrower than 440 px (four or five words fit in more: a laptop of 1280 px names them all), in a longer one (a
     worker's) narrower than 560 px. By the count of the tabs, not by a measure of the words: the row does not flicker at its threshold */
  @container views (max-width: 559.98px) { .tab-list:not(.few) .tab:not(.active) .lbl { display: none; } .tab-list:not(.few) .tab { padding: 0 9px; } }
  @container views (max-width: 439.98px) { .tab-list.few .tab:not(.active) .lbl { display: none; } .tab-list.few .tab { padding: 0 9px; } }
  /* …low to the eye, 44 px to the finger, as SessionPane's own tabs are. This row scrolls sideways and would cut the hit area of its tabs: it is
     that much higher itself, and stands where it stood */
  @media (max-width: 599px), (pointer: coarse) {
    .tab-list { position: relative; z-index: 1; padding-block: 5px 7px; margin-block: -5px -7px; }
    .tab { position: relative; min-width: 44px; height: 32px; min-height: 32px !important; padding: 0 10px; justify-content: center; touch-action: manipulation; }
    .tab::after { content: ''; position: absolute; inset: -5px 0 -7px; }
  }
</style>
