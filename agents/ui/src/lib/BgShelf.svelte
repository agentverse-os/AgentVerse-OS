<script lang="ts">
  // The shelf over the composer: all that works beside the conversation right now — the subagents of every group not yet over, the
  // commands left running, the engine's other background tasks — in one line, seen from any place of the feed and after the turn
  // is over. Opened: a row a thing, what went wrong first. Nothing works — no shelf.
  import Icon from './Icon.svelte';
  import { t, tn } from './i18n';
  import type { ShelfItem } from './subagents';
  import { stateWord, timeOf } from './subWords';
  import { opened } from './subOpen.svelte';
  let { items, now, name, working, stopping, onopen, onstop, onstopall }: { items: ShelfItem[]; now: number; name: string; working: boolean; stopping: Record<string, boolean>; onopen: (it: ShelfItem) => void; onstop: (it: ShelfItem) => void; onstopall: () => void } = $props();
  const key = $derived(`dock:${name}`);
  const live = $derived(items.filter(i => i.state === 'working'));
  const counts = $derived.by(() => {
    const a = live.filter(i => i.kind === 'agent').length, c = live.filter(i => i.kind === 'command').length, o = live.length - a - c;
    return [a ? tn('shelf.agents', a) : '', c ? tn('shelf.commands', c) : '', o ? tn('shelf.tasks', o) : ''].filter(Boolean);
  });
  const bad = $derived(items.filter(i => i.state === 'failed').length);
  const lost = $derived(items.filter(i => i.state === 'lost').length);
  const stoppable = $derived(live.filter(i => i.canStop).length);
</script>

<details class="bgdock" data-shelf data-n={items.length} open={opened[key] ?? false} ontoggle={(e) => (opened[key] = e.currentTarget.open)}>
  <summary aria-label={t('shelf.aria')}>
    <span class="chev"><Icon name="chevD" size="s" /></span>
    <span class="st working" role="img" aria-label={stateWord('working')}></span>
    <span class="lbl ell" data-shelf-label><b>{t('shelf.title')}</b>{#each counts as c}{' · '}{c}{/each}{#if bad}{' · '}<span class="bad">{tn('sa.c.failed', bad)}</span>{/if}{#if lost}{' · '}<span class="wait">{tn('sa.c.lost', lost)}</span>{/if}</span>
  </summary>
  <div class="bl">
    {#each items as it (it.key)}
      {@const title = it.kind === 'agent' ? it.name || t('sa.unnamed') : it.name}
      <div class="bi" data-shelf-item={it.kind} data-state={it.state}>
        <span class="st {it.state}" role="img" aria-label={stateWord(it.state)}></span>
        <button class="link nm ell" title={it.sub ? t('sa.open') : it.bg ? t('shelf.show') : title} disabled={!it.sub && !it.bg} onclick={() => onopen(it)}>{#if it.kind === 'command'}<code>{title}</code>{:else}{title}{/if}</button>
        <span class="now ell" class:bad={it.state === 'failed'}>{it.kind === 'agent' && it.sub ? it.now || (it.state === 'lost' ? t('sa.lostLine') : it.state === 'stopped' ? t('sa.stoppedLine') : '') : it.kind === 'command' ? t('shelf.command') : it.kind === 'agent' ? t('sa.tree.tag') : t('shelf.task')}</span>
        <span class="stat">{timeOf(it, now)}</span>
        {#if it.canStop && it.taskId}<button class="ghost icon xs" data-shelf-stop={it.taskId} disabled={stopping[it.taskId]} title={t('sa.stop')} aria-label={t('sa.stopOf', { name: title })} onclick={() => onstop(it)}><Icon name="square" size="s" /></button>{:else}<span class="nob"></span>{/if}
      </div>
    {/each}
    {#if stoppable > 1}<div class="bf">{#if working}<span class="muted ell">{t('shelf.goes')}</span>{/if}<span class="sp"></span><button class="ghost xs danger" data-shelf-stop-all onclick={onstopall}>{t('shelf.stopAll')}</button></div>{/if}
  </div>
</details>
