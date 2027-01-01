<!-- The words of an agent and the files they name (answerLook.svelte.ts): a name whose file is there is pressed — "Download", "Show in 'Files'", "Copy path" —, and
     under the words stand the files they hand over. Whoever shows an answer of an engine in a workspace draws it by this: `around` — the box the words stand in
     there, the tiles come after it. Nothing is asked of the workspace while the answer is not on the screen or is being written. -->
<script lang="ts">
  import { untrack, type Snippet } from 'svelte';
  import AnswerFiles from './AnswerFiles.svelte';
  import Md from './Md.svelte';
  import { AnswerLook, KEPT, onScreen, restless, upOf, type Place } from './answerLook.svelte';
  import type { Turn } from './turnFiles';
  import './answerfiles.css';
  let { text, at, turn, going = false, born = 0, tiles = true, literal = false, live = false, around }: {
    text: string; at: Place; /** its turn, read when the answer is looked at; none — it stands by itself */ turn?: () => Turn | null; /** its turn goes on: what is not there yet may still come */ going?: boolean;
    /** when it came, ms by this device's clock: its files may be newer than what is known of their folder; 0 — it is of the history */ born?: number;
    /** false — the names alone: a step on the way to an answer */ tiles?: boolean; literal?: boolean; live?: boolean; around: Snippet<[Snippet]>;
  } = $props();
  const look = new AnswerLook(() => at, () => turn?.());
  let root = $state<HTMLElement | null>(null);
  function drawn(el: HTMLElement) { root = el; look.drawn(el); }

  $effect(() => { const el = root; if (el && look.names.length) return onScreen(el, (yes) => (look.seen = yes)); });
  // (once it stands still on the screen. A turn that is over may have made files since the last look)
  const due = $derived(look.seen && !live && !at.covered && upOf(at.ws) === 'up'), dir = $derived(at.dir);
  let since = untrack(() => born), went = untrack(() => going);
  $effect(() => {
    void look.names; void dir; if (went && !going) since = Date.now(); went = going; if (!due) return;
    let h = 0; const go = () => { const ms = restless(); if (ms) h = window.setTimeout(go, ms + 1); else void look.look(since); }; h = window.setTimeout(go, Math.max(60, look.peace - Date.now())); return () => clearTimeout(h);
  });
  // (a picture the answer shows by its path has been sent for: its place is kept, higher than the words that stood there; then it has come, or has not)
  $effect(() => { for (const i of look.paint()) keep(i, KEPT - 20); });
  function came(e: Event) { const i = e.target as HTMLElement; if (!i.dataset.wf || 'came' in i.dataset) return; i.dataset.came = ''; keep(i, i.offsetHeight - KEPT); }

  function press(e: MouseEvent) { if (e.button || getSelection()?.isCollapsed === false) return; const m = look.markOf(e); if (m) { e.preventDefault(); e.stopPropagation(); void look.press(m); } }
  function key(e: KeyboardEvent) { const m = (e.target as Element).closest<HTMLElement>('[data-wf]'); if (m?.dataset.is && (e.key === 'Enter' || e.key === ' ')) { e.preventDefault(); void look.press(m); } }
  $effect(() => {
    const el = root; if (!el || !look.names.length) return; el.addEventListener('click', press); el.addEventListener('keydown', key); el.addEventListener('load', came, true); el.addEventListener('error', came, true);
    return () => { el.removeEventListener('click', press); el.removeEventListener('keydown', key); el.removeEventListener('load', came, true); el.removeEventListener('error', came, true); };
  });

  // A feed holds its place by itself (`overflow-anchor: none` in the chat): one that follows the end stays at the end; in one that is read, what comes, or goes, in the upper half of what is seen leaves the words under it where they are
  function keep(el: HTMLElement, more: number) {
    const box = el.closest<HTMLElement>('.log, .agent-log'); if (!box || !more) return; const b = box.getBoundingClientRect();
    if (box.dataset.following === 'true') box.scrollTop = box.scrollHeight; else if (el.getBoundingClientRect().top < b.top + b.height / 2) box.scrollTop += more;
  }
  const files = $derived(tiles && !live ? look.tiles : []);
  let under = $state<HTMLElement | null>(null), high = 0;
  $effect(() => { void files.length; const el = under, h = el ? el.offsetHeight + 6 : 0; if (el) keep(el, h - high); high = h; });
</script>

{#snippet words()}<Md {text} {literal} {live} names={drawn} />{/snippet}
{@render around(words)}
{#if files.length}<AnswerFiles {files} ws={at.ws} show={at.show} take={(f, open) => look.take(f, open)} menu={(el, f) => look.menu(el, f)} bind:el={under} />{/if}
