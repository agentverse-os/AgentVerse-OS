<!-- "Now" of the bot panel, the block "Chats" of the panel "Work": the mode, the model and effort of the conversation shown, how
     full its context is — all from "bot context" (`now`, `bot`), the record filling in what the adapter does not say. A bot has
     several conversations: the model, the effort and the context here are those of the one the answer is about; a line says how
     many of them are in a turn against "at a time" and how many wait for a slot, and under it they are listed with their states —
     the shown one marked, any other shown by a press. An adapter from before the conversations sends none of it, and nothing of it
     is drawn. The day's spend and the workers at work are blocks of their own on the panel (BotWork.svelte). A conversation a wait
     will wake says when ("waiting ↻ until 15:40" — the time is its record's in the tree), one whose budget holds the bot's events
     "waits for you"; while the bot has a budget of its conversations, each says what it spent without the owner's word against it
     ("without your word: $0.12 of $2.00") — under its line, or, for a bot with one conversation, under the chips. -->
<script lang="ts">
  import type { Bot, SessionInfo } from './api';
  import type { PanelContext, ThreadView } from './botContext';
  import { data, when } from './state.svelte';
  import { threadWord, spentWords } from './botWaits';
  import { limitUntil } from './botPause';
  import { threadsOf } from './botThreads';
  import { firstWords, firstTone } from './botRequests';
  import { t, tn } from './i18n';
  import Icon from './Icon.svelte';
  import Unseen from './Unseen.svelte';
  import { chatKey, marks } from './readMarks.svelte';
  let { bot, cx, onthread }: { bot: Bot; cx: PanelContext; onthread?: (x: ThreadView) => void } = $props();
  /** A conversation's name on the panel: the common chat's own words, the session's title; without one (the workspace
   *  does not have its session) — when it was opened */
  const nameOf = (x: ThreadView) => (x.common ? t('bots.chat') : x.title || (x.created_at ? t('bots.th.untitled', { when: when(x.created_at) }) : '—'));
  const now = $derived(cx.now);
  const mode = $derived(cx.bot.mode ?? bot.mode);
  const model = $derived((cx.bot.model || bot.model || t('rt.modelDefault')).replace(/^claude-/, ''));
  const effort = $derived(cx.bot.effort || bot.effort || '');
  const ctxPct = $derived(now.context_pct == null ? null : Math.round(now.context_pct));
  /** a conversation's record in the tree: when a wait wakes it */
  const record = (x: ThreadView) => data.infoOf({ project: bot.workspace, kind: 'session', id: x.session }) as SessionInfo | null;
  /** the one conversation of a bot that has no others: its budget under the chips */
  const only = $derived(cx.threads.length === 1 ? cx.threads[0] : null);
  /** How many wait for a slot, and how many for the owner's word: the adapter's `threads_waiting` counts both, and only the
   *  first is "in line". The adapter says the second itself (`threads_held`): the first is the rest, no list counted; an
   *  adapter before it — the conversations' own states tell them apart (one from before the conversations sends none: its
   *  count, as it was). Everything is read before the conditions (Svelte 5.57) */
  const counts = $derived.by(() => {
    const all = now.threads_waiting; const h = now.threads_held; const list = cx.threads;
    if (h != null && all != null) return { inLine: Math.max(0, all - h), held: h };
    return { inLine: list.length ? list.filter(x => x.state === 'waiting_slot').length : (all ?? 0), held: list.filter(x => x.state === 'waiting_budget').length };
  });
  const inLine = $derived(counts.inLine);
  const held = $derived(counts.held);
  /** how many the usage limit of their account holds and the owner's pause — counted in neither: they wait for the reset or for
   *  the lifting; an adapter from before says nothing of them */
  /** …of them, those at the end of the chain of continuations (no time of a reset: the adapter's own, else the record's) — they wait for
   *  the owner's word or another sign-in, not for a reset: said apart */
  const stood = $derived(cx.threads.filter(x => x.state === 'waiting_limit' && (x.limit_until ?? limitUntil(record(x))) == null).length);
  const limited = $derived(Math.max(0, (now.threads_limit ?? 0) - stood));
  const pausedN = $derived(now.threads_paused ?? 0);
  /** how many the core's spending stop holds — counted in neither, they wait for the limit to let go */
  const spendN = $derived(now.threads_host_limit ?? 0);
  /** the record's entry of a conversation — one the bot opened itself is marked so, and its first turn is said until it reaches the
   *  engine */
  const opened = $derived(new Map(threadsOf(bot).filter(x => x.by === 'bot').map(x => [x.session, x])));
</script>

<div class="now" data-now>
  <div class="chips">
    <span class="chip"><Icon name="shield" size="s" /> {mode === 'full' ? t('bots.modeChip.full') : t('bots.modeChip.dispatcher')}</span>
    <span class="chip mono" title={t('bots.f.model')}>{model}{effort ? ` · ${effort}` : ''}</span>
    {#if ctxPct != null}<span class="chip ctx" class:warn={ctxPct >= 80}><span class="ring" style="--p: {Math.max(0, Math.min(100, ctxPct))}" aria-hidden="true"></span>{t('bp.now.ctx', { pct: ctxPct })}</span>
    {:else if !now.running}<span class="chip muted">{t('bp.now.idle')}</span>{/if}
  </div>
  {#if only?.budget}<div class="row tb" data-thread-budget={only.common ? 'chat' : only.session}><span class="v wrap">{spentWords(only.budget)}</span></div>{/if}
  {#if now.max_threads != null && now.threads_in_turn != null}
    <div class="row" data-now-threads><span class="k">{t('bp.now.threads')}</span><span class="v wrap">{t('bp.now.inTurn', { n: now.threads_in_turn, max: now.max_threads })}{#if inLine}<span class="wait" data-now-waiting>{' · '}{tn('bp.now.inLine', inLine)}</span>{/if}{#if held}<span class="wait held" data-now-held>{' · '}{tn('wait.budget.heldN', held)}</span>{/if}{#if limited}<span class="wait held" data-now-limit>{' · '}{t('pz.now.limit', { n: limited })}</span>{/if}{#if stood}<span class="wait held" data-now-stood>{' · '}{tn('pz.now.stood', stood)}</span>{/if}{#if pausedN}<span class="wait" data-now-paused>{' · '}{t('pz.now.paused', { n: pausedN })}</span>{/if}{#if spendN}<span class="wait held" data-now-spend-held>{' · '}{t('hl.now.n', { n: spendN })}</span>{/if}</span></div>
  {/if}
  {#if cx.threads.length > 1}
    <ul class="ths" aria-label={t('bp.now.threads')} data-now-list>
      {#each cx.threads as x (x.session)}
        <!-- (the time of a wake: the adapter's own, else the conversation's record in the tree) -->
        {@const word = threadWord(x.state, record(x), x.wait_until, x.limit_until)}
        {@const ob = x.common ? null : opened.get(x.session) ?? null}
        {@const fw = firstWords(ob)}
        {@const n = marks.n(chatKey(bot.workspace, x.session))}
        <li><button type="button" class="th" class:fresh={n > 0} class:shown={x.shown} class:tbd={!!x.budget || !!fw} data-thread={x.common ? 'chat' : x.session} data-state={x.state} data-opened-by={ob ? 'bot' : undefined} aria-current={x.shown ? 'true' : undefined} title={`${x.shown ? nameOf(x) : `${t('bp.th.open')}: ${nameOf(x)}`}${ob ? ` · ${t('rq.ob.mark')}` : ''}`} onclick={() => onthread?.(x)}>
          <Icon name={x.common ? 'home' : ob ? 'bot' : 'chat'} size="s" /><span class="tt">{nameOf(x)}</span>{#if ob}<span class="ob-mk" data-opened-mark>{t('rq.ob.pill')}</span>{/if}{#if x.shown}<span class="mk">{t('bp.th.shown')}</span>{/if}{#if word && !(n && x.state === 'idle')}<span class="tw {x.state}">{word}</span>{/if}{#if n}<Unseen {n} />{/if}
          <!-- what it spent without the owner's word, in a line of its own under the title -->
          {#if x.budget}<span class="tb" data-thread-budget={x.common ? 'chat' : x.session}>{spentWords(x.budget)}</span>{/if}
          <!-- the first turn of a conversation the bot opened, until it reaches the engine -->
          {#if fw}<span class="tb ob-first {firstTone(ob?.first)}" data-first={ob?.first} data-first-why={ob?.first_why}>{fw}</span>{/if}
        </button></li>
      {/each}
    </ul>
  {/if}
</div>

<style>
  .now { display: flex; flex-direction: column; gap: 7px; min-width: 0; font-size: 12.5px; }
  .chips { display: flex; flex-wrap: wrap; gap: 6px; min-width: 0; }
  .chips .chip { max-width: 100%; overflow: hidden; text-overflow: ellipsis; }
  .ring { width: 12px; height: 12px; border-radius: 50%; flex: none; background: conic-gradient(var(--accent) calc(var(--p) * 1%), var(--line-3) 0); -webkit-mask: radial-gradient(circle at center, transparent 3.5px, #000 4px); mask: radial-gradient(circle at center, transparent 3.5px, #000 4px); }
  .ctx.warn .ring { background: conic-gradient(var(--warn) calc(var(--p) * 1%), var(--line-3) 0); }
  .row { display: flex; align-items: center; gap: 10px; min-width: 0; color: var(--fg-2); flex-wrap: wrap; }
  /* a label longer than the column (another language) moves its own value, not into it */
  .k { flex: none; min-width: 84px; color: var(--fg-3); }
  /* a value of two parts wraps inside its own column, under its first line */
  .v.wrap { flex: 1 1 120px; min-width: 0; white-space: normal; overflow-wrap: anywhere; }
  .v .wait { color: var(--fg-3); }
  .v .wait.held { color: var(--warn-text, var(--warn)); }
  /* the bot's conversations: one line each — the title is cut, the mark and the state stay whole */
  .ths { list-style: none; margin: 0; padding: 0; display: flex; flex-direction: column; gap: 1px; min-width: 0; }
  .th { display: flex; align-items: center; justify-content: flex-start; gap: 7px; width: 100%; height: auto; min-height: 28px; padding: 3px 6px; border: 0; border-radius: var(--r-1); background: transparent; color: var(--fg-2); font-size: 12.5px; text-align: left; }
  .th:hover { background: var(--bg-3); }
  .th.shown { background: var(--accent-soft); color: var(--fg-1); }
  .th > :global(svg) { flex: none; color: var(--fg-3); }
  .tt { flex: 1 1 auto; min-width: 0; overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }
  .mk { flex: none; font-size: 10.5px; padding: 0 6px; border-radius: 999px; border: 1px solid rgb(var(--accent-rgb) / .35); color: var(--accent-text); white-space: nowrap; }
  .tw { flex: none; font-size: 11.5px; color: var(--fg-3); white-space: nowrap; }
  .tw.waiting, .tw.waiting_budget, .tw.waiting_limit, .tw.waiting_host_limit, .tw.waiting_day { color: var(--warn-text, var(--warn)); } .tw.working { color: var(--fg-1); } .tw.missing { color: var(--bad); }
  /* what waits for an event: the colour of a task that waits */
  .tw.waiting_wake, .tw.paused, .tw.waiting_settings { color: var(--info-text, var(--info)); }
  /* a conversation with a budget: what it spent without the owner's word under its title — whole, wrapping: the words of the
     turns without a price are at its end */
  .th.tbd { flex-wrap: wrap; row-gap: 1px; }
  .th .tb { flex: 1 0 100%; min-width: 0; padding-left: 21px; white-space: normal; overflow-wrap: anywhere; line-height: 1.35; font-size: 11.5px; color: var(--fg-3); }
  .row.tb { color: var(--fg-3); font-size: 12px; }
  .th .ob-first.warn { color: var(--warn-text, var(--warn)); } .th .ob-first.bad { color: var(--bad); }
  /* one the bot opened itself: a quiet mark, as "shown" is one — it stays whole, the title gives way */
  .ob-mk { flex: none; font-size: 10.5px; padding: 0 6px; border-radius: 999px; border: 1px solid var(--line-2); color: var(--fg-3); white-space: nowrap; }
  @media (pointer: coarse) { .th { min-height: 44px; font-size: 13.5px; } }
  .v { flex: none; white-space: nowrap; }
</style>
