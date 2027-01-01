<!-- What a start by an event looks at: the branch, the folder and the names of the files, the chat, the kind and the words of the feed — and how often it may start.
     In a box on the card of "Start" (`onclose`: Escape closes it), unfolded on the page of the step. What is typed counts when the field is left. The kind of the
     event itself is a row of its own (parts.svelte.ts). -->
<script lang="ts">
  import { onDestroy, untrack } from 'svelte';
  import { t } from '../i18n';
  import { data } from '../state.svelte';
  import { oneLine, SIZE, stepOfChat } from '../flowsLite';
  import type { Step } from './graph';
  import type { OpenFlow } from './open.svelte';
  import { chatWord, GAPS, gapWords } from './say';
  import DirField from './DirField.svelte';
  let { f, s, onclose }: { f: OpenFlow; s: Step; onclose?: () => void } = $props();
  const uid = $props.id();
  const text = (k: string): string => (typeof s[k] === 'string' ? (s[k] as string) : ''), gap = $derived(typeof s.gap === 'number' ? s.gap : 10), locked = $derived(!!f.locked);
  /** the kinds of the core's feed a workflow may wait for: what a chat does is none, or the runs would start one another */
  const KINDS = ['app', 'update', 'backup', 'workspace', 'project', 'account', 'host', 'perimeter', 'grant', 'system'];
  /** The chats a start may wait for: those the owner sees in the workspace. Not a step's, not one of a room, no worker of a bot (the service passes them by as well). */
  const chats = $derived.by(() => {
    const list = (data.project(f.ws)?.sessions ?? []).filter((x) => { const o = x as { id: string; origin?: unknown; room?: unknown; bot?: { kind?: string } | null }; return !stepOfChat(x) && o.origin !== 'room' && !o.room && o.bot?.kind !== 'worker'; });
    return list.map((x) => ({ id: x.id, name: chatWord(f.ws, x.id) })).slice(0, 200);
  });
  /** a field that is typed in: what stands there while the caret is in it; saved when it is left — also when the box goes away with the caret in it */
  let typed = $state<{ k: string; v: string } | null>(null);
  function keep() { const x = typed; typed = null; if (x) f.set(s.id, { [x.k]: oneLine(x.v, SIZE[x.k as 'branch' | 'names' | 'contains']) }); }
  onDestroy(() => untrack(keep));
  const keys = (e: KeyboardEvent) => { if (e.key === 'Escape') { if (!onclose) return; e.preventDefault(); e.stopPropagation(); keep(); onclose(); } else if (e.key === 'Enter' && !e.isComposing && e.currentTarget instanceof HTMLInputElement) { e.preventDefault(); e.currentTarget.blur(); } };
</script>

{#snippet line(k: 'branch' | 'names' | 'contains', label: string, ph: string, hint = '')}
  <div class="fl-f"><label for="{uid}-{k}">{label}</label><input id="{uid}-{k}" class:sm={!!onclose} type="text" maxlength={SIZE[k]} placeholder={ph} autocomplete="off" autocapitalize="off" spellcheck="false" enterkeyhint="done" disabled={locked} data-watch={k} value={typed?.k === k ? typed.v : text(k)}
    onfocus={(e) => { typed = { k, v: e.currentTarget.value }; }} oninput={(e) => { typed = { k, v: e.currentTarget.value }; }} onblur={keep} onkeydown={keys} />{#if hint}<p class="hint">{hint}</p>{/if}</div>
{/snippet}

<div class="fl-watch" class:fl-tight={!!onclose} data-watch-of={text('on')}>
  {#if s.on === 'commit'}{@render line('branch', t('fl.ev.branch'), t('fl.ev.branchPh'))}
  {:else if s.on === 'file'}
    <div class="fl-f"><span class="fl-l">{t('fl.ev.folder')}</span><DirField ws={f.ws} value={text('folder')} bare onchange={(d) => f.set(s.id, { folder: d })} />{#if !text('folder')}<p class="hint">{t('fl.ev.folderOwn')}</p>{/if}</div>
    {@render line('names', t('fl.ev.names'), t('fl.ev.namesPh'))}
  {:else if s.on === 'chat'}
    <div class="fl-f"><label for="{uid}-c">{t('fl.ev.which')}</label><select id="{uid}-c" class:sm={!!onclose} disabled={locked} data-watch="chat" value={text('chat')} onchange={(e) => f.set(s.id, { chat: e.currentTarget.value })} onkeydown={keys}>
      <option value="">{t('fl.ev.any')}</option>{#each chats as c (c.id)}<option value={c.id}>{c.name}</option>{/each}{#if text('chat') && !chats.some((c) => c.id === text('chat'))}<option value={text('chat')}>{chatWord(f.ws, text('chat'))}</option>{/if}</select></div>
  {:else if s.on === 'feed'}
    <div class="fl-f"><label for="{uid}-k">{t('rt.eventKind')}</label><select id="{uid}-k" class:sm={!!onclose} disabled={locked} data-watch="event" value={text('event')} onchange={(e) => f.set(s.id, { event: e.currentTarget.value })} onkeydown={keys}>
      <option value="">{t('rt.eventAny')}</option>{#each KINDS.includes(text('event')) || !text('event') ? KINDS : [...KINDS, text('event')] as k (k)}<option value={k}>{k}</option>{/each}</select></div>
    {@render line('contains', t('fl.ev.words'), t('fl.ev.wordsPh'))}
  {/if}
  <div class="fl-f"><label for="{uid}-g">{t('fl.ev.gap')}</label><select id="{uid}-g" class:sm={!!onclose} disabled={locked} data-watch="gap" value={String(gap)} onchange={(e) => f.set(s.id, { gap: Number(e.currentTarget.value) })} onkeydown={keys}>{#each GAPS as n (n)}<option value={String(n)}>{gapWords(n)}</option>{/each}</select>
    <p class="hint">{t('fl.ev.many')}</p></div>
</div>

<style>
  .fl-watch { display: grid; grid-template-columns: minmax(0, 1fr); gap: 12px; min-width: 0; } .fl-watch.fl-tight { gap: 10px; padding: 10px; }
  @media (pointer: coarse) { :is(select, input) { min-height: 44px; font-size: 16px; } }
</style>
