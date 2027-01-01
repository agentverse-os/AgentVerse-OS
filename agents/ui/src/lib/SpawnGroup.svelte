<script lang="ts">
  // The subagents a turn started, as one line of the feed: how many, how they stand, how long, how many tokens — folded until asked,
  // because the answer matters more than the roster. Opened: a row a subagent; a row unfolds to its task and what it brought back.
  // One subagent alone is its own row: its name says more than "1 subagent".
  import Icon from './Icon.svelte';
  import { t, tn } from './i18n';
  import { sumGroup, tok, type Sub, type Work } from './subagents';
  import { facts, groupStat, nowLine, stateWord, timeOf, verdict } from './subWords';
  import { opened } from './subOpen.svelte';
  let { ids, work, now, stopping, onopen, onstop }: { ids: string[]; work: Work; now: number; stopping: Record<string, boolean>; onopen: (id: string) => void; onstop: (s: Sub) => void } = $props();
  const list = $derived(ids.map(i => work.subs.get(i)).filter((s): s is Sub => !!s));
  const sum = $derived(sumGroup(list));
  const said = $derived(verdict(sum));
  const stat = $derived(groupStat(sum, now));
</script>

{#snippet row(s: Sub)}
  {@const key = `sa:${s.id}`}
  {@const at = nowLine(s)}
  {@const time = timeOf(s, now)}
  {@const name = s.name || t('sa.unnamed')}
  <details class="sa" data-sub={s.id} data-state={s.state} open={opened[key] ?? false} ontoggle={(e) => (opened[key] = e.currentTarget.open)}>
    <summary>
      <span class="chev"><Icon name="chevD" size="s" /></span>
      <span class="st {s.state}" role="img" aria-label={stateWord(s.state)}></span>
      <span class="nm ell">{name}</span>
      <span class="now ell {at.tone}">{at.text}</span>
      <span class="stat">{time}{#if s.tokens != null}<span class="tk">{time ? ' · ' : ''}{tok(s.tokens)}</span>{/if}</span>
      <button class="ghost icon xs kid-open" data-sub-open={s.id} title={t('sa.open')} aria-label={t('sa.openOf', { name })} onclick={(e) => { e.preventDefault(); onopen(s.id); }}><Icon name="panel" size="s" /></button>
    </summary>
    <div class="sa-body">
      {#if s.prompt}<p class="task">{s.prompt}{s.promptCut ? '…' : ''}</p>{/if}
      {#if s.state === 'done' && s.result}<div class="res">{s.result}</div>
      {:else if s.state === 'failed'}<div class="res bad">{s.result || t('sa.pane.failed')}</div>
      {:else if s.state === 'lost'}<div class="res warn">{t('sa.lostText')}</div>{/if}
      {#if facts(s)}<div class="facts">{facts(s)}</div>{/if}
      <div class="row acts">
        <button class="xs" data-sub-open={s.id} onclick={() => onopen(s.id)}><Icon name="panel" size="s" /> {t('sa.open')}</button>
        {#if s.canStop}<button class="xs danger" data-sub-stop={s.id} disabled={stopping[s.id]} onclick={() => onstop(s)}><Icon name="square" size="s" /> {stopping[s.id] ? t('sa.stopping') : t('sa.stop')}</button>{/if}
      </div>
    </div>
  </details>
{/snippet}

{#if list.length === 1}
  <div class="spawn solo" data-spawn={ids[0]} data-n="1">{@render row(list[0])}</div>
{:else if list.length}
  {@const key = `g:${ids[0]}`}
  <details class="spawn" data-spawn={ids[0]} data-n={list.length} data-live={sum.live ? '' : undefined} open={opened[key] ?? false} ontoggle={(e) => (opened[key] = e.currentTarget.open)}>
    <summary>
      <span class="chev"><Icon name="chevD" size="s" /></span>
      <Icon name="bot" size="s" />
      <span class="verb">{tn('sa.kicked', list.length)}</span>
      <span class="sum ell">{#each said as p, i (p.state)}{i ? ' · ' : ''}<span class={p.state === 'failed' ? 'bad' : p.state === 'lost' ? 'wait' : ''} data-count={p.state}>{p.text}</span>{/each}</span>
      {#if stat}<span class="stat">{stat}</span>{/if}
      {#if sum.live}<span class="st working" role="img" aria-label={stateWord('working')}></span>{/if}
    </summary>
    <div class="spawn-body">{#each list as s (s.id)}{@render row(s)}{/each}</div>
  </details>
{/if}
