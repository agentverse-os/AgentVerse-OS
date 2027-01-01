<!-- The strip of a conversation by voice over the composer of its chat: what goes on, how long, "Mute", where the voice sounds, "Finish"; where one
     did not begin or broke off — why, and what may be done. What is said is in the feed. -->
<script lang="ts">
  import { onDestroy, untrack } from 'svelte';
  import { talk, elsewhere, type Voice } from './talk.svelte';
  import { clock, voiceOf } from './talks';
  import type { Way } from './talkOut';
  import { menu } from './menu.svelte';
  import type { SessionInfo } from './api';
  import { ui } from './state.svelte';
  import { t } from './i18n';
  import Icon from './Icon.svelte';
  import TalkBars from './TalkBars.svelte';
  import './talk.css';
  // `free` — the name of the chat's mode when its agent asks for nothing: what is said aloud is done at once, whoever says it
  // `voice` — whose voice the chat is talked with (talk.svelte.ts), `doing` — what its agent is at now
  let { project, id, info, voice, free = '', doing = '' }: { project: string; id: string; info: SessionInfo | null; voice: Voice; free?: string; doing?: string } = $props();

  const on = $derived(talk.is(project, id));
  const note = $derived(on ? null : talk.noteOf(project, id));
  const other = $derived(!on && !note && elsewhere(info));
  let now = $state(Date.now());
  $effect(() => { if (!on) return; const i = setInterval(() => (now = Date.now()), 500); return () => clearInterval(i); });
  const waits = $derived(talk.agent === 'waiting');

  // whether it is in sight is the store's to find out (the bar over the app); begun from the keyboard, the focus comes here — the button
  // that had it is gone —, and goes back to the composer when the strip goes with it
  let byKey = false; let composer: Element | null = null;
  function strip(node: HTMLElement) {
    const off = talk.strip(node); composer = node.closest('.chat-composer');
    if (talk.byKey) { talk.byKey = false; node.querySelector<HTMLElement>('.tk-b')?.focus(); }
    return { destroy() { off(); if (byKey) setTimeout(() => { if (!document.activeElement || document.activeElement === document.body) composer?.querySelector<HTMLElement>('.composer-talk:enabled, textarea')?.focus(); }, 60); byKey = false; } };
  }
  // a device is called by its name, a way of the phone — by what it is
  const wayItem = (w: Way) => ({ label: w.role === 'device' ? w.name : t(`talk.out.${w.role}`), hint: w.role === 'device' ? '' : w.name, checked: w.id === (talk.way?.id ?? ''), on: () => void talk.choose(w) });
  const outs = (e: MouseEvent) => {
    e.stopPropagation();
    menu.show(e.currentTarget as HTMLElement, [{ header: true, label: t(talk.ways.length ? 'talk.out.title' : 'talk.out.only', voiceOf(talk.agentKind, talk.name)) }, ...talk.ways.map(wayItem), ...(talk.ways.length ? [{ sep: true }] : []), { icon: 'volume', label: t('talk.out.test'), keep: true, on: () => void talk.ring() }]);
  };
  const end = (e: MouseEvent) => { byKey = !e.detail; void talk.end(); };
  // (a menu outlives its button: with the conversation over there is nothing to choose in it)
  onDestroy(() => { composer = null; });
  $effect(() => { if (!on) untrack(() => { if (menu.open && menu.anchor?.hasAttribute('data-talk-out')) menu.close(); }); });
  const act = () => {
    const a = note?.act;
    if (a === 'settings') { talk.note = null; ui.settingsTab = 'voice'; ui.section = 'settings'; ui.popen = false; }
    else if (a === 'limits') { talk.note = null; ui.section = 'models'; ui.popen = false; }
    else void talk.start(project, id, { take: a === 'take', force: a === 'force' }, voice);
  };
</script>

{#if on}
  <div class="talk-strip" class:wait={waits} role="region" aria-label={t('talk.title')} data-talk={talk.phase} data-talk-status={talk.status} use:strip>
    <div class="tk-main">
      <TalkBars mode={talk.bars} level={talk.level} />
      <b class="tk-state" role="status">{talk.words}</b>{#if doing && talk.name && talk.atWork}<span class="tk-doing" title={doing} data-talk-doing>: {doing}</span>{/if}
      {#if free}<span class="tk-free" title={t('talk.free')} data-talk-free>{free}</span>{/if}
      <span class="tk-time" class:few={talk.left !== null} title={talk.left !== null ? t('talk.few') : undefined}>{talk.since ? clock((now - talk.since) / 1000) : ''}</span>
    </div>
    <div class="tk-acts">
      <button class="tk-b" class:off={talk.muted} aria-label={talk.muted ? t('talk.unmute') : t('talk.mute')} title={talk.muted ? t('talk.unmute') : t('talk.mute')} disabled={talk.phase === 'ending'} onclick={() => talk.mute()}><Icon name={talk.muted ? 'micoff' : 'mic'} size="s" /><span>{talk.muted ? t('talk.unmute') : t('talk.mute')}</span></button>
      <button class="tk-b ico" aria-label={t('talk.out.btn')} title={t('talk.out.btn')} aria-haspopup="menu" disabled={talk.phase !== 'live'} data-talk-out={talk.way?.role ?? ''} onclick={outs}><Icon name="volume" size="s" /></button>
      <button class="tk-b end" aria-label={t('talk.end')} title={t('talk.end')} disabled={talk.phase === 'ending'} onclick={end}><Icon name="phoneoff" size="s" /><span>{t('talk.end')}</span></button>
    </div>
  </div>
{:else if note}
  <div class="composer-notice talk-note" class:info={!note.bad} role={note.bad ? 'alert' : 'status'} data-talk-note>
    <Icon name="talk" size="s" /><span>{note.text}</span>
    {#if note.act}<button class="xs act" onclick={act}>{note.act === 'limits' ? t('budget.open') : t(`talk.act.${note.act}`)}</button>{/if}
    <button class="xs ghost" aria-label={t('common.close')} onclick={() => (talk.note = null)}><Icon name="x" size="s" /></button>
  </div>
{:else if other}
  <div class="composer-notice info talk-note" role="status" data-talk-elsewhere>
    <Icon name="talk" size="s" /><span>{t('talk.other')}</span>
    <button class="xs act" onclick={() => talk.start(project, id, { take: true }, voice)}>{t('talk.act.take')}</button>
  </div>
{/if}
