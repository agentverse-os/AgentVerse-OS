<!-- A question of a bot to the owner on one of its tasks: the same view in the card of the task and in "Inbox". What the bot said stands in
     its own bubble under its portrait and name — the question, the context (folded when it is long), the options it offers, the one it
     recommends marked "recommended": an option is the bot's words, not a button of the system, and a press answers with it. Under the bubble
     — "your own answer", a field of up to 2000 characters (a question without options has the field only). While an answer is on its way the
     buttons are off, and a second press sends nothing; what the service refuses stands here in its words, and what was typed stays
     (botAsk.svelte.ts keeps it by the task, for both places). A stopped workspace: the buttons are off, the reason is said, and "Start the
     workspace" starts it. What the bot wrote is text, never markup. A question asked anew while it is shown comes into the same view: the
     field and what is typed in it stay where they are, the focus too; words typed for the question before stand under the new one with a word
     that they were, and do not go until the owner says they fit it; the new options take no press for the first moment, so that a press meant
     for the question before does not answer this one. The keyboard's focus stays where the owner is: a button that is off while an answer
     goes keeps it (it is `aria-disabled`, not `disabled`), "Your own answer…" gives it to the field and "Cancel" back, a question that comes
     in the place of the one the owner was at gives it to its text; "Sending the answer…" is a live region that is always there. The workspace
     is told by its status: starting — said so, and its start is off until the tree says it runs or failed; stopping, failed, stopped — each
     in its own words. With a service that has the host's inbox an answer to a workspace that takes none now is recorded and goes by itself —
     the host wakes the workspace for it when "wake on a message" is on: the buttons are on, and the words say what comes of it; an answer
     that waits in the inbox stands as 'The answer is recorded: "…" — it goes when …' by its record (the question stays on the card until the
     adapter says so) and takes no second answer; one not delivered is said, and the question takes a new one. The core's spending limit used
     up (the bot's verdict at the service) — said before a press: the service takes no answer while it holds (402, said in its words after a
     press as any refusal); the buttons stay on, the service decides. -->
<script lang="ts">
  import { untrack, tick } from 'svelte';
  import { data, actions, when } from './state.svelte';
  import { pendingOf, setPending, sendAnswer, sendAgain, typeText, textFits, staleText, wsPhase, answerOf, recordedText, type AskTarget, type AnswerOutcome, type WsPhase } from './botAsk.svelte';
  import { isOpen, whyWords, stateWord, downWords } from './botInbox';
  import { pauseOf } from './botPause';
  import { spendOf, exhausted } from './botLimits';
  import { oneLine } from './botWorkers';
  import { ANSWER_MAX, type ItemAsk, type Closed } from './botItems';
  import { t, tn, locale } from './i18n';
  import Icon from './Icon.svelte';
  import BotAvatar from './BotAvatar.svelte';
  let { bot, n, ask, epoch, status, reachable = null, workspace, onanswered, onrefused, onstart, oninbox }: {
    bot: { id: string; name: string; avatar: string | null }; n: number; ask: ItemAsk; epoch: string | null; workspace: string;
    /** the workspace's status as the tree has it (`running`, `stopped`, `starting`, `stopping`, `pending`, `failed` …), else
     *  the service's word; null — not known */
    status: string | null;
    /** whether the workspace's agentd answers, as the tree says (null — not said): one that runs and does not answer takes
     *  no answer either, as it opens no conversation ("+ chat") */
    reachable?: boolean | null;
    onanswered?: (r: Closed) => void; onrefused?: (status: number | null, words: string) => void;
    /** the owner pressed "Start the workspace" here (the card of a task gives him the task's state once it runs) */
    onstart?: () => void;
    /** the way to "Inbox", where the card of an answer not delivered is (the card of a task has it; "Inbox" themselves do not) */
    oninbox?: () => void;
  } = $props();
  const uid = $props.id();
  const p = $derived(pendingOf(bot.id, n));
  const target = $derived<AskTarget>({ bot: bot.id, n, ask, epoch });
  /** characters as the service counts them */
  const chars = (s: string) => [...s].length;
  const words = $derived(p.text.trim());
  const over = $derived(chars(p.text) > ANSWER_MAX);
  /** the words were typed for another question — the one this replaced */
  const stale = $derived(staleText(p, ask.id));
  /** The question was replaced a moment ago: its options take no press yet */
  let fresh = $state(false);
  const FRESH_MS = 700;
  let shownAsk = untrack(() => ask.id);
  let freshTimer: ReturnType<typeof setTimeout> | undefined;
  let rootEl = $state<HTMLElement | null>(null); let qEl = $state<HTMLElement | null>(null); let ownOpenEl = $state<HTMLElement | null>(null);
  /** Before a new question is drawn: whether the owner is at this question — at an option, a button of it — and not in the
   *  field he types in (the field stays, and so does the focus in it) */
  let preAsk = untrack(() => ask.id); let refocus = false;
  $effect.pre(() => {
    const id = ask.id;
    untrack(() => { if (id === preAsk) return; preAsk = id; const a = document.activeElement; refocus = !!rootEl && !!a && a !== textEl && rootEl.contains(a); });
  });
  $effect(() => {
    const id = ask.id;
    untrack(() => {
      if (id === shownAsk) return;
      shownAsk = id; ctxOpen = false; fresh = true;
      clearTimeout(freshTimer); freshTimer = setTimeout(() => (fresh = false), FRESH_MS);
      // the owner was at the question before: he is at the new one's words now
      if (refocus) { refocus = false; qEl?.focus(); }
    });
  });
  $effect(() => () => clearTimeout(freshTimer));
  /** where the workspace is: the answer can go (`up`) when it runs and its agentd answers; else why not */
  const phase = $derived<WsPhase>(wsPhase(workspace, status, reachable));
  /** the service has the host's inbox: an answer to a workspace that takes none now is recorded and goes by itself */
  const recordable = $derived(data.hasInbox());
  const up = $derived(phase === 'up' || recordable);
  /** this question's answer in the host's inbox: one that waits (it takes no second answer), or one not delivered */
  const rec = $derived(answerOf(bot.id, n, ask.id));
  const waiting = $derived(!!rec && isOpen(rec));
  /** what a workspace that takes no answer now comes to with the inbox — the words the composer of its conversation says of a message
   *  (botInbox.ts `downWords`: by what holds the wake, the switch, "Stop everything"): the host wakes it; not before a time; the spending
   *  limit takes no answer; the switch is off; it starts; its agent is silent */
  const downSaid = $derived.by(() => {
    const ph = phase; const wakes = data.wakes(); const w = data.wakeOf(workspace); const stopAll = data.knows('bot_pause') === true && pauseOf(data.bot(bot.id))?.by === 'stop_all';
    return downWords({ running: status === 'running', reachable, starting: ph === 'starting', wake: w, wakes, stopAll, ws: workspace }, 'answer');
  });
  /** …the core's spending limit holds the wake: no answer is recorded while it does (the warning's tone) */
  const downSpent = $derived.by(() => { const w = data.wakeOf(workspace); const on = data.wakes(); const ph = phase; return on && ph !== 'up' && ph !== 'unreachable' && w?.state === 'held' && w.held === 'budget'; });
  /** the core's spending limit is used up: no answer is taken while it holds (the bot's verdict at the service — its whole record: the
   *  question's own `bot` is its name and picture). Of a workspace that does not run — only with a service that looks at its verdict
   *  there too (`data.spendSaid`); a service from before says nothing of it */
  const spentOut = $derived.by(() => { const out = exhausted(spendOf(data.bot(bot.id))); const said = data.spendSaid(status === 'running'); return out && said; });
  /** …while the workspace takes no answer now: said once, in the place of the words of what comes of an answer ("…I will record the
   * answer, start the workspace and pass it on" would not be true: the service answers 402) */
  const downOut = $derived(spentOut && recordable && phase !== 'up');
  /** the start is off while the workspace is starting, or stopping */
  const startOff = $derived(phase === 'starting' || phase === 'stopping');
  function start() { if (startOff) return; onstart?.(); void actions.startWorkspace(workspace); }
  const off = $derived(!up || p.busy || fresh || waiting);
  /** a context longer than a few lines is folded to them */
  const ctxLong = $derived(ask.context.length > 280 || ask.context.split('\n').length > 4);
  let ctxOpen = $state(false);
  /** what the service said, and the answer to send again — this question's only */
  const error = $derived(p.errorFor === ask.id ? p.error : '');
  const retry = $derived(p.retry && p.retry.body.ask === ask.id ? p.retry : null);
  function after(o: AnswerOutcome | null) { if (!o) return; if (o.ok) onanswered?.(o.r); else onrefused?.(o.status, o.words); }
  async function pick(i: number) { if (off) return; after(await sendAnswer(target, { option: i })); }
  async function send() { if (off || !words || over || stale) return; after(await sendAnswer(target, { text: words })); }
  let textEl = $state<HTMLTextAreaElement | null>(null);
  /** the owner says the words typed for the question before fit this one: the field is his again */
  function fits() { textFits(bot.id, n, ask.id); void tick().then(() => textEl?.focus()); }
  async function again() { if (off) return; after(await sendAgain(target)); }
  /** "Your own answer…": the field, and the owner in it; "Cancel": the field folded (what is typed stays), the owner back at the
  button */
  async function openOwn() { if (!up) return; setPending(bot.id, n, { own: true }); await tick(); textEl?.focus(); }
  async function closeOwn() { if (p.busy) return; setPending(bot.id, n, { own: false }); await tick(); ownOpenEl?.focus(); }
</script>

<div class="ba" data-ask={ask.id} data-ask-of={n} aria-busy={p.busy} bind:this={rootEl}>
  <!-- what the bot said: whose words they are stands over them -->
  <div class="ba-said" role="group" aria-labelledby="{uid}-who">
    <div class="ba-who" id="{uid}-who"><BotAvatar avatar={bot.avatar} size={20} /><span class="nm"><b>{bot.name}</b>{' '}{t('ask.asks')}</span>{#if ask.at}<span class="at num">{when(ask.at)}</span>{/if}</div>
    <p class="ba-q" tabindex="-1" data-ask-question bind:this={qEl}>{ask.question}</p>
    {#if ask.context}
      <div class="ba-ctx" class:folded={ctxLong && !ctxOpen} id="{uid}-ctx" data-ask-context>{ask.context}</div>
      {#if ctxLong}<button type="button" class="xs ghost ba-more" aria-expanded={ctxOpen} aria-controls="{uid}-ctx" data-ask-context-toggle onclick={() => (ctxOpen = !ctxOpen)}><Icon name="chevD" size="s" /> {ctxOpen ? t('ask.ctxLess') : t('ask.ctxMore')}</button>{/if}
    {/if}
    {#if ask.options.length}
      <div class="ba-opts" data-ask-options>
        {#each ask.options as o, i (i)}
          <button type="button" class="ba-opt" class:rec={ask.recommended === i} data-ask-option={i} aria-disabled={off || undefined} onclick={() => pick(i)}>
            <span class="ol">{o.label}</span>{#if ask.recommended === i}<span class="rc" data-ask-recommended>{t('ask.recommended')}</span>{/if}
            {#if o.detail}<span class="od">{o.detail}</span>{/if}
          </button>
        {/each}
      </div>
    {/if}
  </div>
  {#if phase !== 'up'}
    <!-- the answer goes to the workspace, and it does not take one now: the buttons wait for it, and why is said — stopped (it
         can be started from here), starting (its start is off), stopping, failed to start; it runs and its agentd does not answer
         (as "+ chat", nothing to start). With the host's inbox — the buttons are on, and the words say what comes of an answer:
         recorded, and the host wakes the workspace for it, or it waits for its start -->
    <div class="ba-stop" class:rec={recordable && !downSpent && !downOut} role="status" data-ask-stopped={phase} data-ask-recordable={recordable || undefined} data-ask-wake-held={recordable && (downSpent || downOut) ? 'budget' : undefined}>
      <span>{downOut ? t('ib.ask.n.heldBudget') : recordable ? downSaid : t(phase === 'unreachable' ? 'ask.unreachable' : phase === 'starting' ? 'ask.startingWs' : phase === 'stopping' ? 'ask.stoppingWs' : phase === 'failed' ? 'ask.failedWs' : 'ask.stopped', { ws: workspace })}</span>
      {#if phase !== 'unreachable'}<button type="button" class="sm" data-ask-start aria-disabled={startOff || undefined} onclick={start}><Icon name="play" size="s" /> {phase === 'starting' ? t('ask.starting') : t('ask.start')}</button>{/if}
    </div>
  {/if}
  {#if spentOut && !downOut}<p class="ba-spent" role="status" data-ask-spent>{t('hl.ask.out')}</p>{/if}
  {#if ask.options.length && !p.own}
    <button type="button" class="sm ghost ba-own-open" data-ask-own-open aria-disabled={!up || undefined} bind:this={ownOpenEl} onclick={openOwn}><Icon name="edit" size="s" /> {t('ask.ownOpen')}</button>
  {:else}
    <div class="ba-own" data-ask-own>
      <label class="nl" for="{uid}-own">{ask.options.length ? t('ask.own') : t('ask.ownOnly')}</label>
      <!-- the bot asked anew while the owner typed: the words stay, and say whose question they were typed for -->
      {#if stale}<div class="ba-stale" role="alert" data-ask-stale><span>{t('ask.stale')}</span><button type="button" class="xs" data-ask-stale-ok onclick={fits}>{t('ask.staleOk')}</button></div>{/if}
      <textarea id="{uid}-own" rows="3" value={p.text} disabled={!up} readonly={p.busy} placeholder={t('ask.ownPlaceholder')} data-ask-text bind:this={textEl} oninput={(e) => typeText(bot.id, n, ask.id, e.currentTarget.value)}></textarea>
      <!-- how much too long, in the forms of the number and its digits in the app's language -->
      {#if over}{@const by = chars(p.text) - ANSWER_MAX}<p class="ba-err" role="status" data-ask-over>{tn('ask.over', by, { n: by.toLocaleString(locale()) })}</p>{/if}
      <div class="acts">
        {#if ask.options.length}<button type="button" class="sm ghost" data-ask-own-close aria-disabled={p.busy || undefined} onclick={closeOwn}>{t('rt.cancel')}</button>{/if}
        <button type="button" class="sm primary" data-ask-send aria-disabled={off || !words || over || stale || undefined} onclick={send}>{t('ask.send')}</button>
      </div>
    </div>
  {/if}
  <!-- this question's answer in the host's inbox: one that waits — where it goes, by its record; one not delivered — why, and that a new
       answer can be given (its card is in "Inbox" and under the composer of its conversation) -->
  <p class="ba-rec" role="status" data-ask-recorded={rec?.state}>{#if rec}{waiting ? recordedText(rec) : t('ib.ask.lastFailed', { label: oneLine(rec.text, 80) || '…', why: whyWords(rec, data.wakeOf(workspace), data.wakes()) || stateWord(rec) })}{#if !waiting && oninbox}{' '}<button type="button" class="ba-inbox" data-ask-recorded-inbox onclick={oninbox}>{t('ib.item.toInbox')}</button>{/if}{/if}</p>
  <!-- a live region that is always there: its words come and go, so that a screen reader says them -->
  <p class="ba-busy" role="status" data-ask-live>{#if p.busy}<span class="spin" aria-hidden="true"></span><span data-ask-busy>{t('ask.sending')}</span>{/if}</p>
  {#if error && !p.busy}
    <div class="ba-err box" role="alert" data-ask-error>
      <!-- the service's words after the app's own: not taken (a refusal it was sure of), or it may not have arrived -->
      <span>{t(p.status != null && p.status < 500 ? 'ask.refused' : 'ask.mayBeLost', { why: error })}</span>
      {#if retry}<span class="hint">{t('ask.retryHint')}</span><button type="button" class="xs" data-ask-retry aria-disabled={off || undefined} onclick={again}>{t('ask.retry')}</button>{/if}
    </div>
  {/if}
</div>

<style>
  .ba { display: flex; flex-direction: column; gap: 8px; min-width: 0; }
  /* the bot's words: a bubble of its own, under its portrait and name — not a block of the system's buttons */
  .ba-said { display: flex; flex-direction: column; gap: 6px; min-width: 0; padding: 8px 10px 10px; border-left: 3px solid var(--accent); border-radius: 0 var(--r-2) var(--r-2) 0; background: var(--bg-2); }
  .ba-who { display: flex; align-items: center; gap: 6px; min-width: 0; font-size: 12px; color: var(--fg-3); }
  .ba-who :global(.bot-ava) { flex: none; }
  .ba-who .nm { flex: 1 1 auto; min-width: 0; overflow-wrap: anywhere; }
  .ba-who b { color: var(--fg-1); font-weight: 600; }
  .ba-who .at { flex: none; font-size: 11.5px; }
  .ba-q { margin: 0; font-size: 13.5px; font-weight: 600; line-height: 1.4; color: var(--fg-1); overflow-wrap: anywhere; min-width: 0; }
  .ba-ctx { margin: 0; font-size: 12.5px; line-height: 1.5; color: var(--fg-2); white-space: pre-wrap; overflow-wrap: anywhere; min-width: 0; }
  .ba-ctx.folded { max-height: 4.5em; overflow: hidden; mask-image: linear-gradient(to bottom, #000 55%, transparent); -webkit-mask-image: linear-gradient(to bottom, #000 55%, transparent); }
  .ba-more { align-self: flex-start; color: var(--fg-3); }
  .ba-more[aria-expanded="true"] :global(svg) { transform: rotate(180deg); }
  /* an option: the bot's words in a reply of its own — the name, "recommended" by the one it recommends, the line that
     explains it; as wide as the bubble, a long word wraps */
  .ba-opts { display: flex; flex-direction: column; gap: 6px; min-width: 0; margin-top: 2px; }
  .ba-opt { display: flex; flex-wrap: wrap; align-items: baseline; justify-content: flex-start; gap: 2px 8px; width: 100%; height: auto; min-height: 36px; padding: 7px 11px; border: 1px solid var(--line-2); border-radius: var(--r-2); background: var(--bg-1); color: var(--fg-1); font-weight: 400; text-align: left; white-space: normal; min-width: 0; }
  .ba-opt:hover:not([aria-disabled="true"]) { border-color: rgb(var(--accent-rgb) / .6); background: var(--bg-3); }
  /* a button that is off keeps the focus (aria-disabled): it looks off, and a press does nothing */
  .ba button[aria-disabled="true"]:not(.ba-opt) { opacity: .45; cursor: not-allowed; }
  /* an option that takes no press now keeps its words as they are — they are the bot's question, read to decide whether to
     start the workspace —: only its frame is quieter */
  .ba-opt[aria-disabled="true"] { cursor: not-allowed; border-color: var(--line-1); border-style: dashed; background: transparent; }
  .ba-q:focus { outline: none; } .ba-q:focus-visible { outline: 2px solid rgb(var(--accent-rgb) / .6); outline-offset: 2px; border-radius: 2px; }
  .ba-opt.rec { border-color: rgb(var(--accent-rgb) / .45); }
  .ba-opt .ol { min-width: 0; font-size: 13px; line-height: 1.35; overflow-wrap: anywhere; }
  .ba-opt .rc { flex: none; padding: 0 7px; border-radius: 999px; border: 1px solid rgb(var(--accent-rgb) / .5); color: var(--accent); font-size: 11px; line-height: 18px; }
  .ba-opt .od { flex: 1 0 100%; min-width: 0; font-size: 12px; line-height: 1.4; color: var(--fg-3); overflow-wrap: anywhere; }
  .ba-stop { display: flex; align-items: center; gap: 6px 10px; flex-wrap: wrap; padding: 6px 9px; border-radius: var(--r-1); background: var(--warn-soft); color: var(--fg-1); font-size: 12px; line-height: 1.45; }
  /* with the host's inbox the answer is taken all the same: information, not a warning */
  .ba-stop.rec { background: var(--bg-3); }
  .ba-rec { margin: 0; font-size: 12px; line-height: 1.45; color: var(--fg-1); overflow-wrap: anywhere; }
  .ba-rec:empty { margin-top: -8px; }
  .ba-inbox { display: inline; height: auto; min-height: 0; padding: 0; border: 0; background: transparent; color: var(--fg-1); font: inherit; text-decoration: underline dotted rgb(var(--accent-rgb) / .7); text-underline-offset: 3px; cursor: pointer; }
  .ba-inbox:hover { color: var(--accent); }
  @media (any-pointer: coarse), (max-width: 599px) { .ba-inbox { padding: 6px 0; } }
  .ba-stop > span { flex: 1 1 180px; min-width: 0; overflow-wrap: anywhere; }
  .ba-stop > button { flex: none; }
  /* the core's spending limit used up: the warning's tone, its words readable */
  .ba-spent { margin: 0; padding: 6px 9px; border-radius: var(--r-1); background: var(--warn-soft); color: var(--fg-1); font-size: 12px; line-height: 1.45; overflow-wrap: anywhere; }
  .ba-own-open { align-self: flex-start; }
  .ba-own { display: flex; flex-direction: column; gap: 5px; min-width: 0; }
  .ba-own .nl { font-size: 12px; color: var(--fg-2); }
  .ba-own textarea { width: 100%; font-size: 12.5px; line-height: 1.5; resize: vertical; }
  /* words typed for the question before: said over them, with the owner's way to say they fit the new one */
  .ba-stale { display: flex; align-items: center; gap: 4px 8px; flex-wrap: wrap; padding: 6px 9px; border: 1px solid var(--warn); border-radius: var(--r-1); background: var(--warn-soft); color: var(--fg-1); font-size: 12px; line-height: 1.45; }
  .ba-stale > span { flex: 1 1 180px; min-width: 0; overflow-wrap: anywhere; }
  .ba-stale > button { flex: none; }
  .acts { display: flex; justify-content: flex-end; gap: 8px; flex-wrap: wrap; }
  .ba-busy { margin: 0; display: flex; align-items: center; gap: 7px; font-size: 12px; color: var(--fg-3); }
  /* nothing to say: no line, and no gap for it in the column */
  .ba-busy:empty { margin-top: -8px; }
  .ba-err { margin: 0; font-size: 12px; color: var(--bad); overflow-wrap: anywhere; }
  .ba-err.box { display: flex; align-items: center; gap: 4px 8px; flex-wrap: wrap; padding: 6px 9px; border-radius: var(--r-1); background: var(--bad-soft); color: var(--fg-1); }
  .ba-err.box > span:first-child { flex: 1 1 100%; min-width: 0; }
  .ba-err .hint { flex: 1 1 160px; min-width: 0; color: var(--fg-3); }
  .spin { width: 12px; height: 12px; border-radius: 50%; border: 2px solid currentColor; border-right-color: transparent; animation: baspin .8s linear infinite; display: inline-block; flex: none; }
  @keyframes baspin { to { transform: rotate(360deg); } }
  /* a finger, or a window as narrow as a phone: every button of the question at least 44 px high, the options as wide as the
     screen lets them — the one rule of the presses of the tasks and the questions */
  @media (any-pointer: coarse), (max-width: 599px) {
    .ba-opt { min-height: 44px; padding: 9px 12px; }
    .ba-opt .ol { font-size: 14px; }
    .ba-own-open, .acts button, .ba-stop > button, .ba-err button, .ba-more, .ba-stale > button { min-height: 44px; }
  }
  @media (prefers-reduced-motion: reduce) { .spin { animation: none; } }
</style>
