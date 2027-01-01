<script lang="ts">
  // A subagent's own feed: who it is and how it stands, the task it was given, what it did — its words, and its calls folded into
  // runs said in words — and its last word. Beside the conversation while there is room (the conversation stays at work: the owner
  // writes to the main agent, answers its requests); over it on a narrow screen (`covers`), as a view with an address of its own.
  // The owner reads it and may stop it; its answer goes to the agent that started it.
  import { untrack } from 'svelte';
  import Icon from './Icon.svelte';
  import Answer from './Answer.svelte';
  import type { Place } from './answerLook.svelte';
  import { NO_TURN, trailOf, wroteIn } from './turnFiles';
  import SpawnGroup from './SpawnGroup.svelte';
  import BgLine from './BgLine.svelte';
  import { t, tn } from './i18n';
  import { menu, type MenuItem } from './menu.svelte';
  import { stepsOf, tok, type Bg, type Sub, type Work } from './subagents';
  import { runWords, stateWord, timeOf } from './subWords';
  import { opened } from './subOpen.svelte';
  let { id, work, now, project, covers, canRead, stopping, label, summary, at: place, onpick, onstop, onstopbg, onwhere, onclose }: {
    id: string; work: Work; now: number; project: string; covers: boolean; canRead: boolean; stopping: Record<string, boolean>;
    label: (name: string) => string; summary: (name: string, input: any) => string; /** where the names of files in its words are told from */ at: Place;
    onpick: (id: string | null) => void; onstop: (s: Sub) => void; onstopbg: (b: Bg) => void; onwhere: (id: string) => void; onclose: () => void;
  } = $props();
  const sub = $derived(work.subs.get(id) ?? null);
  const name = $derived(sub ? sub.name || t('sa.unnamed') : t('sa.pane.title'));
  /** the subagents the same agent started — the ones "‹ ›" walks through */
  const sibs = $derived(sub ? [...work.subs.values()].filter(s => s.parent === sub.parent) : []);
  const at = $derived(sub ? sibs.indexOf(sub) : -1);
  const steps = $derived.by(() => {
    if (!sub) return [];
    const all = stepsOf(sub, work); const last = all[all.length - 1];
    // its last word is said once — in "Result", not twice
    if (sub.state === 'done' && last?.type === 'text' && last.text.trim() === sub.result.trim()) all.pop();
    return all;
  });
  const line2 = $derived(sub ? [stateWord(sub.state), timeOf(sub, now), sub.tokens != null ? t('sa.tokens', { n: tok(sub.tokens) }) : '', sub.kind, sub.model].filter(Boolean).join(' · ') : '');
  function step(d: number) { if (sibs.length > 1 && at >= 0) onpick(sibs[(at + d + sibs.length) % sibs.length].id); }
  /** every subagent of the conversation, each under the one that started it */
  function roster(): { s: Sub; depth: number }[] {
    const all = [...work.subs.values()]; const out: { s: Sub; depth: number }[] = [];
    const walk = (parent: string | null, depth: number) => { for (const s of all) if (s.parent === parent) { out.push({ s, depth }); if (depth < 6) walk(s.id, depth + 1); } };
    walk(null, 0);
    return out;
  }
  function pick(e: MouseEvent) {
    const items: MenuItem[] = [{ label: t('sa.pane.main'), icon: 'chat', hint: t('sa.pane.mainHint'), on: () => onpick(null) }, { sep: true },
      ...roster().map(({ s, depth }): MenuItem => ({ label: `${'\u2003'.repeat(depth)}${s.name || t('sa.unnamed')}`, icon: 'bot', hint: [stateWord(s.state), timeOf(s, now)].filter(Boolean).join(' · '), checked: s.id === id, on: () => onpick(s.id) }))];
    menu.show(e.currentTarget as HTMLElement, items);
  }
  let logEl = $state<HTMLDivElement | undefined>(undefined);
  // another subagent opened in the same place is read from its top too
  $effect(() => { void id; untrack(() => { if (logEl) logEl.scrollTop = 0; }); });
</script>

<section class="agent-pane" class:covers data-agent-pane={id} data-state={sub?.state} aria-label={t('sa.pane.title')}>
  <header class="agent-head">
    <div class="l1">
      {#if covers}<button class="ghost icon sm back" data-agent-close title={t('sa.pane.back')} aria-label={t('sa.pane.back')} onclick={onclose}><Icon name="chevronLeft" size="s" /></button>{/if}
      {#if sub}<span class="st {sub.state}" role="img" aria-label={stateWord(sub.state)}></span>{/if}
      <button class="ghost who" data-agent-pick aria-haspopup="menu" aria-label={t('sa.pane.pick', { name })} title={t('sa.pane.pickTitle')} onclick={pick}><b class="ell">{name}</b><Icon name="chevD" size="s" /></button>
      <span class="sp"></span>
      {#if sub}
        <button class="ghost icon xs" data-agent-step="-1" disabled={sibs.length < 2} title={t('sa.pane.prev')} aria-label={t('sa.pane.prev')} onclick={() => step(-1)}><Icon name="chevronLeft" size="s" /></button>
        <span class="muted pos" data-agent-pos>{t('sa.pane.pos', { i: at + 1, n: sibs.length })}</span>
        <button class="ghost icon xs" data-agent-step="1" disabled={sibs.length < 2} title={t('sa.pane.next')} aria-label={t('sa.pane.next')} onclick={() => step(1)}><Icon name="chevronRight" size="s" /></button>
      {/if}
      {#if !covers}<button class="ghost icon xs" data-agent-close title={t('sa.pane.close')} aria-label={t('sa.pane.close')} onclick={onclose}><Icon name="x" size="s" /></button>{/if}
    </div>
    {#if line2}<div class="l2" data-agent-line>{line2}</div>{/if}
  </header>
  <div class="agent-log" bind:this={logEl}>
    {#if !sub}
      <div class="muted empty">{t('sa.pane.gone')}</div>
    {:else}
      {#if sub.prompt}<section class="prompt" data-agent-prompt><span class="h-sec">{t('sa.pane.prompt')}</span><div class="txt">{sub.prompt}{sub.promptCut ? '…' : ''}</div></section>{/if}
      {#each steps as st (st.key)}
        {#if st.type === 'text'}
          <Answer text={st.text} at={place} turn={() => ({ ...NO_TURN, trail: () => trailOf(sub.events, sub.events.length - 1, place.dir) })} tiles={false}>{#snippet around(words)}<div class="say" data-seq={st.seq}>{@render words()}</div>{/snippet}</Answer>
        {:else if st.type === 'run'}
          {@const errs = st.calls.filter(c => c.result?.error).length}
          {@const rk = `run:${st.key}`}
          <details class="arun" data-run data-live={st.live ? '' : undefined} open={opened[rk] ?? false} ontoggle={(e) => (opened[rk] = e.currentTarget.open)}>
            <summary><span class="chev"><Icon name="chevD" size="s" /></span><span class="sent ell" data-run-words>{runWords(st.calls, st.live)}</span>{#if errs}<span class="bad errs">{tn('run.errors', errs)}</span>{/if}{#if st.live}<span class="st working" role="img" aria-label={stateWord('working')}></span>{/if}</summary>
            <div class="arun-body">
              {#each st.calls as c (c.id)}
                <details class="acall" class:err={c.result?.error}>
                  <summary><b>{label(c.name)}</b><span class="muted mono ell">{summary(c.name, c.input)}</span>{#if c.result}<span class="badge {c.result.error ? 'bad' : 'ok'}">{c.result.error ? t('agents.toolError') : t('agents.toolDone')}</span>{:else if sub.state === 'working'}<span class="badge going"><span class="spin"></span>{t('cmp.running')}</span>{/if}</summary>
                  <pre class="mono">{JSON.stringify(c.input, null, 1)}</pre>
                  {#if c.result}<pre class="mono res">{c.result.text.slice(0, 4000)}</pre>{/if}
                </details>
              {/each}
            </div>
          </details>
        {:else if st.type === 'spawn'}
          <SpawnGroup ids={st.ids} {work} {now} {stopping} onopen={(i) => onpick(i)} {onstop} />
        {:else}
          {@const b = work.bgs.get(st.id)}
          {#if b}<BgLine bg={b} {now} {project} {canRead} {stopping} onstop={onstopbg} />{/if}
        {/if}
      {/each}
      {#if !steps.length && sub.state === 'working'}<div class="muted empty">{t('sa.pane.empty')}</div>{/if}
      {#if sub.state === 'done'}
        <section class="ending" data-agent-ending="done"><span class="h-sec">{t('sa.pane.result')}</span>{#if sub.result}<Answer text={sub.result} at={place} turn={() => ({ ...NO_TURN, ...wroteIn(sub.events, place.dir), trail: () => trailOf(sub.events, sub.events.length - 1, place.dir) })}>{#snippet around(words)}<div class="say">{@render words()}</div>{/snippet}</Answer>{:else}<div class="say"><span class="muted">{t('sa.pane.noReply')}</span></div>{/if}</section>
      {:else if sub.state === 'failed'}
        <section class="ending bad" data-agent-ending="failed"><span class="h-sec">{t('sa.pane.failed')}</span><div class="say txt">{sub.result || t('sa.pane.noReply')}</div></section>
      {:else if sub.state === 'stopped'}
        <section class="ending" data-agent-ending="stopped"><span class="h-sec">{t('sa.pane.stopped')}</span><div class="say muted">{t('sa.pane.stoppedText')}</div></section>
      {:else if sub.state === 'lost'}
        <section class="ending warn" data-agent-ending="lost"><span class="h-sec">{t('sa.pane.lost')}</span><div class="say muted">{t('sa.lostText')}</div></section>
      {/if}
    {/if}
  </div>
  {#if sub}
    <footer class="agent-foot">
      <span class="muted note">{t('sa.pane.foot')}</span><span class="sp"></span>
      <button class="ghost xs" data-agent-where onclick={() => onwhere(sub.id)}>{t('sa.pane.where')}</button>
      {#if sub.canStop}<button class="xs danger" data-sub-stop={sub.id} disabled={stopping[sub.id]} onclick={() => onstop(sub)}><Icon name="square" size="s" /> {stopping[sub.id] ? t('sa.stopping') : t('sa.stop')}</button>{/if}
    </footer>
  {/if}
</section>
