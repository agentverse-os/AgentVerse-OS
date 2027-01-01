<script module lang="ts">
  /** What had the focus before the first of these windows opened: one window may take another's place (the catalog →
   *  "Own server" → the sign-in), and the focus goes back there when the last one closes. */
  let opener: HTMLElement | null = null;
</script>

<script lang="ts">
  // A window of "Settings → MCP servers" and "Settings → Skills": in the middle of the screen on a wide one, a sheet from
  // the bottom on a phone (mcpskills.css). Modal: the shade takes every press outside the window and closes it, Tab keeps
  // inside, Esc closes, the focus returns where it was. (It is drawn where its tab is, inside the app: the app is not made
  // inert for it as ui/dialog.ts does for the dialogs drawn beside the app — that would make the window inert too.) `focus`
  // — the field the window starts in; under a finger nothing is focused for it, so that the keyboard does not cover half of
  // a sheet by itself.
  import { onMount, type Snippet } from 'svelte';
  let { label, cls = '', focus = '', onclose, children }: { label: string; cls?: string; focus?: string; onclose: () => void; children: Snippet } = $props();
  let box = $state<HTMLDivElement | null>(null);
  const targets = () => (box ? [...box.querySelectorAll<HTMLElement>('button:not(:disabled), input:not(:disabled), select:not(:disabled), textarea:not(:disabled), a[href], [tabindex="0"]')].filter((el) => el.getClientRects().length > 0) : []);
  function keys(e: KeyboardEvent) {
    // (the topmost window answers: one that takes another's place is drawn after it)
    const wins = document.querySelectorAll('.ms-win'); if (!box || wins[wins.length - 1] !== box) return;
    if (e.key === 'Escape') { e.preventDefault(); e.stopPropagation(); onclose(); return; }
    if (e.key !== 'Tab') return;
    const list = targets(), first = list[0], last = list.at(-1);
    if (!first) { e.preventDefault(); box.focus(); return; }
    if (e.shiftKey && (document.activeElement === first || !box.contains(document.activeElement))) { e.preventDefault(); last?.focus(); }
    else if (!e.shiftKey && (document.activeElement === last || !box.contains(document.activeElement))) { e.preventDefault(); first.focus(); }
  }
  onMount(() => {
    const active = document.activeElement instanceof HTMLElement ? document.activeElement : null;
    if (active && !active.closest('.ms-win')) opener = active;
    document.addEventListener('keydown', keys, true);
    const coarse = typeof matchMedia === 'function' && matchMedia('(pointer: coarse)').matches;
    requestAnimationFrame(() => {
      if (!box) return;
      const f = focus && !coarse ? box.querySelector<HTMLElement>(focus) : null;
      (f ?? (coarse ? box : targets()[0] ?? box)).focus({ preventScroll: true });
    });
    return () => {
      document.removeEventListener('keydown', keys, true);
      queueMicrotask(() => { if (!document.querySelector('.ms-win') && opener?.isConnected) { opener.focus({ preventScroll: true }); opener = null; } });
    };
  });
</script>

<div class="ms-scrim" role="presentation" onclick={(e) => { if (e.target === e.currentTarget) onclose(); }}>
  <div bind:this={box} class="ms-win {cls}" role="dialog" aria-modal="true" aria-label={label} tabindex="-1">
    <div class="ms-grab" aria-hidden="true"></div>
    {@render children()}
  </div>
</div>
