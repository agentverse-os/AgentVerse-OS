<script lang="ts">
  // A command left running in the background is a line of its own in the feed: it outlives the turn it was started in. The line says
  // how it stands — still running and for how long, or how it ended; opened, the end of what it printed (read from the file the
  // engine writes it to, when the line is opened and every few seconds while the command runs) and the place the whole of it is
  // written to.
  import { untrack } from 'svelte';
  import Icon from './Icon.svelte';
  import { t } from './i18n';
  import { api } from './api';
  import { msg } from './state.svelte';
  import type { Bg } from './subagents';
  import { stateWord, timeOf } from './subWords';
  import { opened } from './subOpen.svelte';
  const TAIL = 16 * 1024;
  /** `canRead` — the adapter serves the end of a file (`fs_tail`): without it the whole file would come, and it may be large */
  let { bg, now, project, canRead, stopping, onstop }: { bg: Bg; now: number; project: string; canRead: boolean; stopping: Record<string, boolean>; onstop: (b: Bg) => void } = $props();
  const key = $derived(`bg:${bg.id}`);
  let text = $state<string | null>(null);
  let err = $state('');
  let loading = $state(false);
  async function load() {
    if (!bg.output || !canRead || loading) return;
    loading = true;
    try { text = await api.fsTail(project, bg.output, TAIL); err = ''; } catch (e) { err = msg(e); } finally { loading = false; }
  }
  // (the command comes anew with every event of the feed — the same command, another object: the reading follows what it says of
  // itself, its state, not the object, or every event of a busy feed would read the file again)
  const live = $derived(bg.state === 'working');
  const isOpen = $derived(opened[key] === true);
  $effect(() => {
    const going = live;
    if (!isOpen) return;
    untrack(() => void load());
    if (!going) return;
    const h = setInterval(() => void load(), 5000);
    return () => clearInterval(h);
  });
  const word = $derived(bg.state === 'done' ? t('bgl.done') : bg.state === 'failed' ? t('bgl.failed') : bg.state === 'stopped' ? t('bgl.stopped') : bg.state === 'lost' ? t('bgl.lost') : '');
</script>

<details class="bgl" data-bg={bg.id} data-state={bg.state} open={opened[key] ?? false} ontoggle={(e) => (opened[key] = e.currentTarget.open)}>
  <summary>
    <Icon name="terminal" size="s" />
    <span class="verb">{t('bgl.label')}</span>
    <code class="what ell">{bg.command}</code>
    {#if bg.state === 'working'}<span class="stat">{timeOf(bg, now)}</span><span class="st working" role="img" aria-label={stateWord('working')}></span>
    {:else}<span class="stat" class:bad={bg.state === 'failed'} class:wait={bg.state === 'lost'}>{[word, timeOf(bg, now)].filter(Boolean).join(' · ')}</span>{#if bg.state === 'lost'}<span class="st lost" role="img" aria-label={stateWord('lost')}></span>{/if}{/if}
    <span class="chev"><Icon name="chevD" size="s" /></span>
  </summary>
  <div class="bgl-body">
    {#if text}<pre class="out mono" data-bg-out>{text}</pre>
    {:else if err}<div class="note bad" role="alert">{t('bgl.readFailed', { why: err })}</div>
    {:else if loading}<div class="note muted">{t('bgl.loading')}</div>
    {:else if bg.output && canRead && text !== null}<div class="note muted">{t('bgl.noOutput')}</div>{/if}
    <div class="bg-foot">
      {#if bg.output}<span class="muted where">{t('bgl.all')}<span class="mono">{bg.output}</span></span>{:else}<span class="muted where">{t('bgl.noFile')}</span>{/if}
      <span class="sp"></span>
      {#if bg.output && canRead}<button class="xs ghost" disabled={loading} onclick={() => void load()}><Icon name="refresh" size="s" /> {t('bgl.refresh')}</button>{/if}
      {#if bg.canStop}<button class="xs danger" data-bg-stop={bg.id} disabled={stopping[bg.id]} onclick={() => onstop(bg)}><Icon name="square" size="s" /> {stopping[bg.id] ? t('sa.stopping') : t('sa.stop')}</button>{/if}
    </div>
  </div>
</details>
