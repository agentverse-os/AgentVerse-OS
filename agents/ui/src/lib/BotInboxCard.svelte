<!-- A record of the host's inbox: what it is and its number, its state and why
     — "waits for the workspace — waits for its start: wake on a message is off", "in the chat’s queue", "not delivered — the workspace
     did not start" —, its words (text, never markup, within bounds; the pictures counted), the words of its error, and its presses: a
     card "not delivered" — "Retry" and "Remove"; one that waits — "Remove". "It may have reached the bot" (`unknown`) says before the
     press that a second send may give the bot the message twice, and its press says so too. The same card in a conversation (under the
     composer, where the message would stand) and in "Inbox" (with the bot and the conversation over it — `head`; a class of its own
     there, not the global `.card` of the canvas, whose height on a phone is 70 % of the screen). What a press came to is the parent's to
     say: the card goes away with its record. A busy press keeps the keyboard's focus (`aria-disabled`). -->
<script lang="ts">
  import type { Snippet } from 'svelte';
  import { t, tn } from './i18n';
  import { data } from './state.svelte';
  import { stateWord, whyWords, kindWords, shortText, type InboxEntry } from './botInbox';
  import SentFiles from './SentFiles.svelte';
  let { entry: e, running, busy = null, inbox = false, head, onact }: {
    entry: InboxEntry; running: boolean; busy?: 'retry' | 'dismiss' | null;
    /** the card of "Inbox" (a card of its own), not a line under the composer */
    inbox?: boolean; head?: Snippet; onact: (e: InboxEntry, action: 'retry' | 'dismiss') => void;
  } = $props();
  const why = $derived(whyWords(e, data.wakeOf(e.workspace), data.wakes()));
  /** "Remove": a card "not delivered", a record that waits and is not under way, and one the adapter has while its workspace does not
   * run */
  const canDismiss = $derived(e.state === 'failed' || e.state === 'waiting' || (e.state === 'queued' && !running));
  const unknown = $derived(e.state === 'failed' && e.why === 'unknown');
  const what = $derived(shortText(e));
  /** its words; those of files alone are their names, which stand under them anyway */
  const words = $derived(e.files.length && e.text === e.files.join(', ') ? '' : e.text);
  const tone = $derived(e.state === 'failed' ? 'bad' : e.state === 'queued' || e.state === 'delivering' ? 'go' : 'wait');
</script>

<div class="ibc" class:ibc-card={inbox} class:failed={e.state === 'failed'} data-inbox={e.n} data-inbox-state={e.state} data-inbox-why={e.why ?? undefined} data-inbox-kind={e.kind} aria-busy={!!busy}>
  {#if head}{@render head()}{/if}
  <div class="ibc-l"><span class="ibc-st {tone}" data-inbox-word>{stateWord(e)}</span>{#if why}<span class="ibc-why" data-inbox-why-words>{why}</span>{/if}</div>
  <div class="ibc-k" data-inbox-what title={kindWords(e, true)}>{kindWords(e)}</div>
  {#if words || e.images}<div class="ibc-t" title={words} data-inbox-text>{words}{#if e.cut}…{/if}{#if e.images}{#if words}{' '}{/if}<span class="ibc-img">· {tn('ib.images', e.images)}</span>{/if}</div>{/if}
  {#if e.files.length}<SentFiles files={e.files.map((name) => ({ name }))} />{/if}
  {#if e.error}<div class="ibc-e" data-inbox-error>{e.error}</div>{/if}
  {#if unknown}<div class="ibc-warn" data-inbox-unknown>{t('ib.unknownWarn')}</div>{/if}
  {#if e.state === 'failed' || canDismiss}
    <div class="ibc-acts">
      {#if e.state === 'failed'}<button type="button" class="xs" class:warn={unknown} data-inbox-retry={e.n} aria-disabled={!!busy || undefined} aria-label={t(unknown ? 'ib.retryAnywayOf' : 'ib.retryOf', { what })} onclick={() => { if (!busy) onact(e, 'retry'); }}>{busy === 'retry' ? t('ib.retrying') : t(unknown ? 'ib.retryAnyway' : 'ib.retry')}</button>{/if}
      {#if canDismiss}<button type="button" class="xs ghost" data-inbox-dismiss={e.n} aria-disabled={!!busy || undefined} aria-label={t('ib.dismissOf', { what })} onclick={() => { if (!busy) onact(e, 'dismiss'); }}>{busy === 'dismiss' ? t('ib.dismissing') : t('ib.dismiss')}</button>{/if}
    </div>
  {/if}
</div>

<style>
  .ibc { display: flex; flex-direction: column; gap: 2px; min-width: 0; padding: 5px 8px; border: 1px dashed var(--line-2); border-radius: var(--r-1); background: var(--bg-2); font-size: 12px; line-height: 1.4; }
  /* the card of "Inbox": as high as what it says, on a phone too */
  .ibc.ibc-card { gap: 4px; padding: 10px 12px; border-style: solid; border-radius: var(--r-2); font-size: 12.5px; box-shadow: var(--shadow-1); }
  .ibc.failed { border-style: solid; border-color: var(--bad); }
  .ibc-l { display: flex; flex-wrap: wrap; align-items: baseline; gap: 2px 6px; min-width: 0; }
  .ibc-st { flex: none; font-weight: 600; }
  .ibc-st.wait { color: var(--info-text, var(--info)); } .ibc-st.go { color: var(--fg-1); } .ibc-st.bad { color: var(--bad); }
  /* (the classic scheme's light --bad is 4 : 1 on its whites: its small text darker, as app.css has it for the answers of a wait) */
  :global(:root[data-scheme="classic"][data-theme="light"]) .ibc-st.bad { color: #b22e2e; }
  .ibc-why { min-width: 0; color: var(--fg-2); overflow-wrap: anywhere; }
  .ibc-k { color: var(--fg-3); font-size: 11.5px; overflow-wrap: anywhere; }
  .ibc-t { min-width: 0; color: var(--fg-1); white-space: pre-wrap; overflow-wrap: anywhere; overflow: hidden; display: -webkit-box; -webkit-line-clamp: 3; line-clamp: 3; -webkit-box-orient: vertical; }
  .ibc-img { color: var(--fg-3); }
  .ibc-e { min-width: 0; color: var(--fg-2); font-size: 11.5px; overflow-wrap: anywhere; }
  .ibc-warn { min-width: 0; padding: 4px 7px; border-radius: var(--r-1); background: var(--warn-soft); color: var(--fg-1); overflow-wrap: anywhere; }
  .ibc-acts { display: flex; flex-wrap: wrap; justify-content: flex-end; gap: 6px; margin-top: 2px; }
  .ibc-acts button[aria-disabled="true"] { opacity: .5; cursor: not-allowed; }
  /* a finger, or a window as narrow as a phone: the presses 44 px high (the one rule of the presses of the bots) */
  @media (any-pointer: coarse), (max-width: 599px) { .ibc-acts button { min-height: 44px; min-width: 44px; } }
</style>
