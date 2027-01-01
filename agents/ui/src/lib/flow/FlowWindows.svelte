<script module lang="ts">
  import { fold } from '../fold.svelte';
  import type { MenuItem } from '../menu.svelte';
  import { ui } from '../state.svelte';
  import { toast } from '../toast.svelte';
  import { t as say } from '../i18n';
  import { flows, type OpenFlow as F } from './open.svelte';
  import { nav } from './nav.svelte';
  import { limitWords } from './say';
  export type FlowWindow = 'limit' | 'dir' | 'copy';
  /** The items of "⋯": the three small windows, on a phone "Redo" — its bar has no room for it —, and the end. */
  export function moreItems(f: F, show: (what: FlowWindow) => void): MenuItem[] {
    const r = f.row; if (!r) return []; const phone = ui.isPhone || !!fold.span;
    return [
      { icon: 'wallet', label: say('fl.lim.item'), hint: limitWords(r), on: () => show('limit') },
      { icon: 'folder', label: say('fl.dir.item'), hint: r.dir || say('fl.d.home'), on: () => show('dir') },
      { icon: 'copy', label: say('fl.copy.item'), on: () => show('copy'), disabled: !f.graph },
      ...(phone ? [{ icon: 'redo', label: say('fl.redo'), on: () => void f.redo(), disabled: !f.canRedo }] : []),
      { sep: true },
      { icon: 'trash', label: say('fl.del.item'), danger: true, on: () => void removeFlow(f) },
    ];
  }
  /** …and before them on the pages of the strip: its other look, the one that is not there now. `turned` — what the page does then. */
  export function laidItem(turned?: () => void): MenuItem {
    const list = flows.laid === 'list'; return { icon: list ? 'strip' : 'rows', label: say(list ? 'fl.view.asStrip' : 'fl.view.asList'), hint: say(list ? 'fl.view.asStripHint' : 'fl.view.asListHint'), on: () => { flows.lay(list ? 'strip' : 'list'); turned?.(); } };
  }
  /** It asks: the runs and the answers go too. The page goes back to the list by itself (FlowPage.svelte), and what was done is said there. */
  export async function removeFlow(f: F): Promise<void> {
    const name = f.row?.name ?? ''; if (!window.confirm(say('fl.del.ask', { name }))) return;
    try { await flows.remove(f.id); toast(say('fl.del.done', { name })); } catch (e) { toast(f.words(e), 'bad'); }
  }
</script>

<!-- The three small windows of "⋯": the money limit, the folder, a copy. Nothing is saved by a button: a field is saved when it is left. Nothing opens over them — a
     message, a menu and the model picker would lie under a window. The browser's Back closes one before it leaves the page (`nav.over`). -->
<script lang="ts">
  import '../mcpskills.css';
  import { onDestroy } from 'svelte';
  import { data } from '../state.svelte';
  import { wsDown } from './say';
  import { locale, t } from '../i18n';
  import MsWindow from '../ui/MsWindow.svelte';
  import { oneLine, refusalWords, SIZE, usd } from '../flowsLite';
  import type { OpenFlow } from './open.svelte';
  import DirField from './DirField.svelte';
  let { f, what, onclose }: { f: OpenFlow; what: FlowWindow; onclose: () => void } = $props();
  let here = true; onDestroy(() => { here = false; });
  /** What is typed counts when the field is left — and Escape, the browser's Back and "Close" take the field away before it is. */
  function shut() { const a = document.activeElement; if (a instanceof HTMLElement && a.closest('.ms-win')) a.blur(); onclose(); }
  $effect(() => { nav.over = shut; return () => { if (nav.over === shut) nav.over = null; }; });
  const uid = $props.id();

  // ---- the limit: off — no limit at all; on — two sums, an empty one is no limit
  const said = (n: number) => (n > 0 ? n.toLocaleString(locale(), { useGrouping: false, maximumFractionDigits: 4 }) : '');
  let on = $state(false), sums = $state({ run: '', day: '' }), bad = $state({ run: false, day: false });
  // svelte-ignore state_referenced_locally
  { const r = f.row; if (r) { on = r.limit_run_usd > 0 || r.limit_day_usd > 0; sums = { run: said(r.limit_run_usd), day: said(r.limit_day_usd) }; } }
  function flip() { on = !on; bad = { run: false, day: false }; if (on) { sums = { run: '5', day: '10' }; f.patch({ limit_run_usd: 5, limit_day_usd: 10 }); } else f.patch({ limit_run_usd: 0, limit_day_usd: 0 }); }
  function keep(k: 'run' | 'day') {
    const s = sums[k].trim().replace(',', '.').replace(/\s/g, ''), n = s === '' ? 0 : /^\d{1,6}(\.\d{1,4})?$/.test(s) ? Number(s) : NaN;
    bad[k] = !(n >= 0 && n <= SIZE.usd); if (!bad[k]) f.patch(k === 'run' ? { limit_run_usd: n } : { limit_day_usd: n });
  }

  // ---- a copy: the scheme as it is, in this workspace — while there is one — or in another
  let ws = $state(''), dir = $state(''), busy = $state(false), no = $state('');
  // svelte-ignore state_referenced_locally
  { ws = data.project(f.ws) ? f.ws : data.projects[0]?.name ?? f.ws; dir = f.row?.dir ?? ''; }
  async function copy() {
    const g = f.graph, r = f.row; if (!g || !r || busy) return; busy = true; no = '';
    try {
      const made = await flows.create({ name: oneLine(t('fl.copy.name', { name: r.name }), SIZE.name), workspace: ws, dir, graph: g, limit_run_usd: r.limit_run_usd, limit_day_usd: r.limit_day_usd });
      if (here) { onclose(); nav.to({ flow: made.id }); }
    } catch (e) { no = refusalWords(e, ws); } finally { busy = false; }
  }
  const title = $derived(t(what === 'limit' ? 'fl.lim.title' : what === 'dir' ? 'fl.d.dir' : 'fl.copy.title'));
</script>

<MsWindow label={title} cls="small" onclose={shut}>
  <div class="ms-db fl-win" data-flow-window={what}>
    <h2>{title}</h2>
    {#if what === 'limit'}
      <label class="fl-sw"><span>{t('fl.lim.switch')}</span><button type="button" class="switch" class:on role="switch" aria-checked={on} aria-label={t('fl.lim.switch')} data-flow-limit onclick={flip}></button></label>
      {#if on}
        {#each ['run', 'day'] as const as k (k)}
          <div class="fl-f"><label for="{uid}-{k}">{t(`fl.lim.${k}`)}</label><input id="{uid}-{k}" data-flow-sum={k} inputmode="decimal" enterkeyhint="done" autocomplete="off" maxlength="12" placeholder={t('fl.lim.none')} aria-invalid={bad[k] || undefined} bind:value={sums[k]} onblur={() => keep(k)} onkeydown={(e) => { if (e.key === 'Enter') e.currentTarget.blur(); }} />{#if bad[k]}<p class="hint bad">{t('fl.lim.bad')}</p>{/if}</div>
        {/each}
        <p class="muted sm">{t('fl.lim.hint')}</p>
      {/if}
    {:else if what === 'dir'}<DirField ws={f.ws} value={f.row?.dir ?? ''} bare onchange={(d) => f.patch({ dir: d })} />
    {:else}
      <div class="fl-f"><label for="{uid}-ws">{t('fl.n.ws')}</label><select id="{uid}-ws" data-flow-ws bind:value={ws}>{#each data.projects as p (p.name)}<option value={p.name}>{wsDown(p.name) ? t('fl.n.wsStopped', { ws: p.name }) : p.name}</option>{/each}</select></div>
      <DirField {ws} value={dir} onchange={(d) => { dir = d; }} />
      {#if f.row?.start.how !== 'manual'}<p class="muted sm">{t('fl.copy.note')}</p>{/if}
      {#if no}<p class="err fl-say-no" role="alert">{no}</p>{/if}
    {/if}
  </div>
  <footer class="ms-df"><span class="sp"></span><button onclick={shut}>{t(what === 'copy' ? 'rt.cancel' : 'common.close')}</button>{#if what === 'copy'}<button class="primary" data-flow-copy aria-disabled={busy || undefined} onclick={() => void copy()}>{#if busy}<i class="fl-spin"></i>{/if}{t('fl.m.copy')}</button>{/if}</footer>
</MsWindow>

<style>
  .fl-win { gap: 14px !important; }
  .fl-sw { display: flex; align-items: center; justify-content: space-between; gap: 12px; font-size: 14px; } .fl-sw > span { min-width: 0; overflow-wrap: anywhere; } .fl-sw > button { flex: none; }
  .fl-win .muted { margin: 0; line-height: 17px; } .fl-say-no { margin: 0; overflow-wrap: anywhere; }
</style>
