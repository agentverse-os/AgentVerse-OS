<!-- "Chronicle" of the bot: one timeline, newest first, by day, built from the fields of the diary's lines — a worker started, done, waiting,
     failed, a budget reached, a new chat, its process again, a compaction, a restart of the adapter, a text or the options changed, a proposal,
     a sleep, a full day, a conversation of the workspace the bot wrote to or stopped, a task closed — and from the history of the texts. Every
     line is worded by the panel from its fields; no text of the adapter is parsed. A line about a worker opens that conversation, as the event
     lines of the chat do; so does a line about another conversation of the workspace while it is there. A worker started on its engine ("… ·
     Codex", `data.engine`), one that hit its limit (`worker_limit`, when it resets), one the platform stopped because the owner narrowed the
     bot's workers (`worker_failed`, `data.reason`). A worker started in a copy of the repository ("… · in the copy bot/pilot/…", `data.copy`,
     `data.branch`), a copy the bot removed (`copy_removed`: with its branch, or the branch stays). The chain of continuations after the limit
     ended (`limit_stopped`), the owner's pause put, lifted and "Stop everything" (`paused`, `unpaused`, `stopped_all`); a worker at its limit
     by its fields ("… — goes on at 14:00 (the sign-in's limit)"), the reasons a worker does not go on, and one "Stop everything" stopped —
     never "ended with an error". A worker's going on by itself called off (`limit_called_off` — who did, when it would have gone on;
     `queue_called_off` — what waited for the owner's pause alone, no word of a limit), a conversation or a worker gone on after the limit
     (`limit_over`: "continuation 1 of 5 (the request again)"), the title of `limit_stopped` from the line itself, the workers of a copy the bot
     removed (`copy_removed`: its `ref` a press, the next ones by name, the rest by number), `waited` of "Stop everything". A title of the diary
     is text within its bound. -->
<script lang="ts">
  import { money, whenWords, engineTitle } from './state.svelte';
  import { engineNamed, resetsOf, oneLine } from './botWorkers';
  import type { ChronEvent, Proposal } from './botContext';
  import { t, tn } from './i18n';
  import { hm, dayHead, dayKey, around, unmark, flushNums } from './botPanel';
  import { isStatus, statusKey, lineText } from './botItems';
  import { CHAIN_MAX, didWords, goesOnWords, failedWords, chainNo } from './botPause';
  import { plainId } from './api';
  import { bounded } from './bounds';
  import { lateDid, spendChron } from './botLimits';
  import Icon from './Icon.svelte';
  import BotFold from './BotFold.svelte';
  let { events, proposals = [], open = $bindable(false), more = false, loading = false, onmore, onworker, onconv, hasConv = () => false, convTitle = () => null, isWorker = () => false, mainChat = null }: { events: ChronEvent[]; proposals?: Proposal[]; open?: boolean; more?: boolean; loading?: boolean; onmore: () => void; onworker: (id: string) => void; onconv?: (id: string) => void; hasConv?: (id: string) => boolean; convTitle?: (id: string) => string | null; isWorker?: (id: string) => boolean; mainChat?: string | null } = $props();
  const todayKey = dayKey(Date.now() / 1000);
  const today = $derived(events.filter(e => dayKey(e.ts) === todayKey).length);
  const days = $derived.by(() => {
    const out: { key: string; head: string; list: ChronEvent[] }[] = [];
    for (const e of [...events].sort((a, b) => b.ts - a.ts)) {
      const k = dayKey(e.ts); let d = out.find(x => x.key === k);
      if (!d) { d = { key: k, head: dayHead(e.ts), list: [] }; out.push(d); }
      d.list.push(e);
    }
    return out;
  });
  const ICON: Record<string, [string, string]> = {
    worker_started: ['play', 'acc'], worker_done: ['check', 'ok'], worker_waiting: ['alert', 'warn'], worker_failed: ['alert', 'bad'], budget_reached: ['wallet', 'warn'],
    chat_started: ['home', ''], chat_process: ['refresh', ''], compacted: ['layers', ''], adapter_restarted: ['refresh', ''], options_changed: ['settings', ''],
    proposal_added: ['sparkles', 'acc'], proposal_accepted: ['check', 'ok'], proposal_rejected: ['x', ''], sleep: ['moon', 'acc'], diary_full: ['alert', 'warn'],
    conversation_message: ['send', 'acc'], conversation_stopped: ['square', 'warn'],
    // the write before compaction (done, or skipped for the day budget) and an entry held by the screening, written with the
    // owner's consent or declined
    context_flush: ['edit', 'acc'], flush_skipped: ['wallet', 'warn'], write_held: ['alert', 'warn'], write_released: ['check', 'ok'], write_dropped: ['x', ''],
    // a task closed; the owner answered the bot's question on one
    item_closed: ['task', 'ok'], item_answered: ['send', 'acc'],
    // a worker hit the limit of its account; the bot removed a copy of the repository it made for its workers
    worker_limit: ['gauge', 'warn'], copy_removed: ['trash', ''],
    // the chain after the limit ended; the owner's pause put and lifted, "Stop everything"
    limit_stopped: ['alert', 'warn'], paused: ['pause', 'warn'], unpaused: ['play', 'ok'], stopped_all: ['square', 'warn'],
    // the core's spending stop put (or held by another limit), lifted
    host_limit: ['gauge', 'warn'], host_limit_over: ['play', 'ok'],
    // a worker's going on by itself called off; a conversation or a worker gone on after the limit
    limit_called_off: ['square', 'warn'], queue_called_off: ['square', 'warn'], limit_over: ['play', 'ok'],
    // a chat went to another engine
    engine_switched: ['refresh', ''],
  };
  /** who called a worker's going on off (`data.by` of `limit_called_off`, `queue_called_off`): the bot's `stop_worker`, the owner's stop of
   *  the worker, "Stop everything", the owner's narrowing of the bot's workers; a word of a later adapter — only that it is called off */
  const BY: readonly string[] = ['bot', 'owner', 'stop_all', 'narrowed'];
  const byWords = (by: unknown) => t(typeof by === 'string' && BY.includes(by) ? `pz.ch.by.${by}` : 'pz.ch.by.other');
  /** A continuation after the limit (`limit_over`): the sentence around the title — 'Chat "Pilot": the limit is reset — continuation
   * 1 of 5 (the request again)'; of a worker, when the tree says its `ref` is one */
  function overLine(e: ChronEvent): [string, string] | null {
    if (e.kind !== 'limit_over') return null;
    const d = e.data; const n = chainNo(d.n);
    const how = d.continues === 'retry' ? t('pz.ch.how.retry') : d.continues === 'continue' ? t('pz.ch.how.continue') : '';
    const key = e.conv && isWorker(e.conv) ? 'pz.ch.overWorker' : 'pz.ch.over';
    return around(n ? key : `${key}Bare`, { n, max: CHAIN_MAX, how });
  }
  /** a title the diary keeps (`data.title`: the workspace's words, 80 characters at the adapter) — text, one line within its bound */
  const TITLE_MAX = 80;
  const SHOWN_WORKERS = 3;
  /** The workers of a copy the bot removed (`copy_removed`): the one that worked in it last (the line's `ref`) — a press that opens it —,
   *  the next ones of `data.workers` by their names in the tree (the first eight characters of an id it does not have), the rest by their
   *  number. Null — a line that names none (an adapter from before) */
  function copyWorkers(e: ChronEvent): { head: string; first: { id: string; name: string }; rest: string } | null {
    if (e.kind !== 'copy_removed') return null;
    const ids = [...new Set([e.worker, ...(Array.isArray(e.data.workers) ? e.data.workers.slice(0, 64) : [])].filter(plainId))];
    if (!ids.length) return null;
    const name = (id: string) => oneLine(convTitle(id), 60) || id.slice(0, 8);
    const more = ids.length - Math.min(ids.length, SHOWN_WORKERS);
    const rest = ids.slice(1, SHOWN_WORKERS).map(id => `, ${name(id)}`).join('') + (more > 0 ? ` ${t('wc.ev.more', { n: more })}` : '');
    return { head: tn('wc.ev.worked', ids.length), first: { id: ids[0], name: name(ids[0]) }, rest };
  }
  /** a copy as a line of the diary names it: its branch, else its name — one line */
  const copyOf = (d: Record<string, any>) => oneLine(d.branch, 100) || oneLine(d.copy, 100);
  const lines = (n: number) => tn('bp.lines', n);
  const what = (f?: string) => (f === 'soul' || f === 'owner' || f === 'memory' ? t(`bp.src.${f}`) : t('bp.ev.aText'));
  function icon(e: ChronEvent): [string, string] {
    if (e.kind === 'text') return e.by === 'outside' ? ['alert', 'warn'] : e.by === 'sleep' ? ['moon', 'acc'] : [e.by === 'owner' ? 'edit' : 'book', ''];
    if (e.kind === 'sleep' && e.data.result === 'failed') return ['alert', 'bad'];
    if (e.kind === 'item_closed' && e.data.status !== 'done') return ['task', ''];
    // (stopped by the owner's narrowing: not the worker's failure)
    if (e.kind === 'worker_failed' && e.data.reason === 'narrowed') return ['square', 'warn'];
    // (one that does not go on by itself, one "Stop everything" stopped — no failure of its own)
    if (e.kind === 'worker_failed' && failedWords(e.data.reason)) return [e.data.reason === 'stopped_by_owner' ? 'square' : 'alert', 'warn'];
    return ICON[e.kind] ?? ['info', ''];
  }
  /** the name of an option as the settings call it: `memory.diary` → "diary", `mode` → "mode" */
  const OPT = ['diary', 'diary_days', 'sleep', 'sleep_when', 'sleep_hour', 'sleep_idle_pct', 'sleep_model', 'sleep_apply', 'owner_approval', 'propose_soul', 'compress_in_chat', 'notify_chat', 'notify_channel', 'language', 'flush', 'flush_pct', 'screen', 'mode', 'max_workers', 'budget_task_usd', 'budget_day_usd', 'model', 'effort'];
  /** the access to the conversations, should the adapter tell its change: `access.conversations`, `.write`, `.selected` */
  const ACCESS = ['conversations', 'write', 'selected'];
  const optName = (k: string) => { if (k.startsWith('access.') && ACCESS.includes(k.slice(7))) return t(`bp.opt.access.${k.slice(7)}`); const b = k.replace(/^memory\./, ''); return OPT.includes(b) ? t(`bp.opt.${b}`) : k; };
  const optVal = (v: unknown, k = '') => (v === true ? t('bp.on') : v === false ? t('bp.off') : Array.isArray(v) ? String(v.length) : k === 'access.conversations' && (v === 'all' || v === 'selected') ? t(v === 'all' ? 'bp.cv.all' : 'bp.cv.selected') : v == null || v === '' ? '—' : String(v));
  const sleepNums = (d: Record<string, any>) => t('bp.sleepNums', { added: d.added ?? 0, merged: d.merged ?? 0, replaced: d.replaced ?? 0, removed: d.removed ?? 0 });
  /** the sentence of a line, from its fields */
  function words(e: ChronEvent): string {
    const d = e.data;
    switch (e.kind) {
      case 'text': {
        const x = e.entry;
        if (e.by === 'outside') return t('bp.ev.outside', { what: what(e.file) });
        if (e.by === 'sleep') return t('bp.ev.sleepText', { nums: x ? sleepNums(x) : '' });
        // a held entry written with the owner's consent that has no `write_released` line of its own
        if (e.by === 'owner' && e.op === 'release') return x?.line ? t('bp.ev.releasedText', { text: unmark(x.line)[0] }) : t('bp.ev.released');
        if (e.by === 'owner') return e.op === 'restore' ? t('bp.ev.ownerRestored', { what: what(e.file) }) : e.op === 'accept' && x?.line ? t('bp.ev.proposalAccepted', { text: x.line }) : t('bp.ev.ownerChanged', { what: what(e.file) });
        const xl = x?.line ? unmark(x.line)[0] : null;
        if (xl && e.op === 'remember') return t(e.file === 'owner' ? 'bp.ev.rememberOwner' : 'bp.ev.remember', { text: xl });
        if (xl && e.op === 'replace') return t('bp.ev.replaced', { text: xl });
        if (xl && e.op === 'forget') return t('bp.ev.forgot', { text: xl });
        if (x && e.op === 'rewrite') return t('bp.ev.rewrote', { what: what(e.file), before: lines(x.before_entries), after: x.after_entries });
        return t('bp.ev.botChanged', { what: what(e.file) });
      }
      case 'sleep':
        if (d.result === 'failed') return t('bp.ev.sleepFailed', { reason: d.reason ?? '—' });
        if (d.result === 'nothing') return t('bp.ev.sleepNothing');
        if (d.result === 'rejected') return t('bp.ev.sleepRejected');
        return t(d.result === 'pending' ? 'bp.ev.sleepPending' : 'bp.ev.sleep', { nums: sleepNums(d) }) + (d.proposals ? ` · ${t('bp.ev.sleepProposals', { n: d.proposals })}` : '');
      case 'options_changed': {
        const ch = Array.isArray(d.changes) ? d.changes : [];
        const what = ch.map((c: any) => `${optName(String(c.key))}: ${optVal(c.from, String(c.key))} → ${optVal(c.to, String(c.key))}`).join('; ');
        return !ch.length ? t('bp.ev.options') : ch.every((c: any) => String(c.key).startsWith('access.')) ? t('bp.ev.accessWhat', { what }) : t('bp.ev.optionsWhat', { what });
      }
      case 'proposal_added': {
        const p = proposals.find(x => x.id === d.id);
        const head = t(d.kind === 'owner' ? (d.by === 'sleep' ? 'bp.ev.proposalOwnerSleep' : 'bp.ev.proposalOwner') : d.by === 'sleep' ? 'bp.ev.proposalSoulSleep' : 'bp.ev.proposalSoul');
        return p ? `${head}: «${p.text}»` : head;
      }
      case 'proposal_accepted': return t(d.kind === 'owner' ? 'bp.ev.acceptedOwner' : 'bp.ev.acceptedSoul');
      case 'proposal_rejected': return t(d.kind === 'owner' ? 'bp.ev.rejectedOwner' : 'bp.ev.rejectedSoul');
      case 'budget_reached': return d.scope === 'task' ? '' : t('bp.ev.budgetDay', { budget: money(d.budget_usd) });
      case 'chat_started': return t('bp.ev.chatNew');
      case 'chat_process': return t('bp.ev.chatProcess');
      case 'compacted': return t('bp.ev.compact');
      case 'adapter_restarted': return t('bp.ev.restart');
      case 'diary_full': return t('bp.ev.diaryFull');
      // what was written before compaction, or why not; an entry held — with its text (from the line's data, secrets masked;
      // the card's while it waits, should the line have none), so that several are told apart; then the outcome
      case 'context_flush': { const nums = flushNums(Number(d.added) || 0, Number(d.notes) || 0); return nums ? t('bp.ev.flush', { nums }) : t('bp.ev.flushNone'); }
      case 'flush_skipped': return t('bp.ev.flushSkipped', { reason: d.reason === 'budget' ? t('bp.ev.flushBudget') : d.reason === 'failed' ? t('bp.ev.flushFailed') : String(d.reason ?? '—') });
      case 'write_held': { const x = e.text || proposals.find(p => p.id === d.id)?.text || ''; return x ? t('bp.ev.heldText', { text: x }) : t('bp.ev.held'); }
      case 'write_released': return t('bp.ev.released');
      case 'write_dropped': return t('bp.ev.dropped');
      // a task closed: who, its title, done or canceled, the note in brief — the workspace's words, cut to a line
      case 'item_closed': {
        const note = lineText(d.note, 160);
        return `${t(d.by === 'owner' ? 'item.feed.closedOwner' : 'item.feed.closed', { title: `«${lineText(d.title, 120)}»`, state: isStatus(d.status) ? t(statusKey(d.status)) : '—' })}${note ? ` — ${note}` : ''}`;
      }
      // the owner answered the bot's question on a task: by an option — its number, the name is the bot's —, or in words
      case 'item_answered': {
        const k = typeof d.option === 'number' && Number.isInteger(d.option) && d.option > 0 ? d.option : null;
        return t(k ? 'item.chron.answeredOption' : 'item.chron.answeredWords', { title: `«${lineText(d.title, 120)}»`, k });
      }
      // the bot removed a copy it made — with its branch, or the branch stays (another branch keeps its commits)
      case 'copy_removed': return t(d.branch_deleted === true ? 'wc.ev.removed' : 'wc.ev.removedKeep', { title: copyOf(d) || '—' });
      // the bot stands at the end of its chain; the owner's pause and "Stop everything" — what it stopped (in which conversation: its
      // title, the line names it by `ref`) (the title as the conversation had it then — `data.title` —, of one closed since too; a line
      // from before — the tree's)
      case 'limit_stopped': { const title = oneLine(d.title, TITLE_MAX) || (e.conv ? oneLine(convTitle(e.conv), 120) : ''); return title ? t('pz.ch.limitStoppedIn', { max: CHAIN_MAX, title: `«${title}»` }) : t('pz.ch.limitStopped', { max: CHAIN_MAX }); }
      // a chat of the bot went to another engine — or back to the one it had just left; one next to the main chat is named
      case 'engine_switched': { const name = e.conv && e.conv !== mainChat ? oneLine(convTitle(e.conv), 120) : ''; const to = engineTitle(oneLine(d.to, 40)) || '—', from = engineTitle(oneLine(d.from, 40)) || '—'; return t(`bp.ev.${d.back === true ? 'engineBack' : 'engine'}${name ? 'Of' : ''}`, { from, to, title: `«${name}»` }); }
      case 'paused': return t(d.by === 'stop_all' ? 'pz.ch.pausedStop' : 'pz.ch.paused');
      case 'unpaused': return t('pz.ch.unpaused');
      // ("Stop everything" that reached the workspace with its settings says what it did then)
      case 'stopped_all': return d.late === true ? t('pz.ch.stoppedAllLate', { did: lateDid(d) }) : t('pz.ch.stoppedAll', { did: didWords(d) });
      // the core's spending stop — by which limit, by another one now, lifted or a day old (botLimits.ts)
      case 'host_limit': case 'host_limit_over': return spendChron(e.kind, d);
      // (a line of a worker with no title — the sentence without it)
      case 'limit_called_off': case 'queue_called_off': { const l = workerLine(e); return l ? `${l[0]}…${l[1]}` : ''; }
      default: return e.kind;
    }
  }
  /** a line about another conversation of the workspace: the sentence around its title in quotes, 'wrote to the
  conversation "…"' */
  function convLine(e: ChronEvent): [string, string] | null {
    if (e.kind === 'conversation_message') return around('bp.ev.convMessage', {});
    if (e.kind === 'conversation_stopped') return around('bp.ev.convStopped', {});
    return null;
  }
  /** a worker's line: the sentence around its title, which opens the conversation */
  function workerLine(e: ChronEvent): [string, string] | null {
    const d = e.data;
    switch (e.kind) {
      case 'worker_started': {
        // (started in a copy — "… · in the copy bot/pilot/…"; "here" is `null`)
        const eng = engineNamed(d.engine); const [a, b] = eng ? around('wk.chron.startOn', { engine: engineTitle(eng) }) : around('bp.ev.workerStart', {});
        const cp = copyOf(d);
        return [a, cp ? `${b} · ${t('wc.in', { title: cp })}` : b];
      }
      case 'worker_done': return around('bp.ev.workerDone', {});
      // (a start its engine refused says so by `data.reason`)
      case 'worker_failed': { const f = failedWords(d.reason); if (f) return around('pz.ch.worker', { what: f }); return around(d.reason === 'narrowed' ? 'wk.chron.narrowed' : d.reason === 'refused' ? 'wk.chron.refused' : 'bp.ev.workerFailed', {}); }
      case 'worker_limit': {
        // (when it goes on, it stands after its continuations; the day budget puts it off — after the limit or the pause)
        const g = goesOnWords(d);
        if (g) return d.day_budget === true ? around('pz.ch.worker', { what: g }) : around('wk.chron.limit', { at: ` — ${g}` });
        const r = resetsOf(d.resets_at); return around('wk.chron.limit', { at: r ? whenWords('wk.chron.reset', r) : '' });
      }
      // its going on by itself called off — after the limit: who did, and when it would have gone on; of what waited for the owner's pause
      // alone: no word of a limit
      case 'limit_called_off': { const w = bounded(d.continues_at, 'time'); return around('pz.ch.calledOff', { by: byWords(d.by), would: w ? whenWords('pz.ch.would', w) : '' }); }
      case 'queue_called_off': return around('pz.ch.queueOff', { by: byWords(d.by) });
      case 'worker_waiting': return around(d.waiting_for ? 'bp.ev.workerWaitingFor' : 'bp.ev.workerWaiting', { detail: d.waiting_for ?? '' });
      case 'budget_reached': return d.scope === 'task' ? around('bp.ev.workerBudget', { spent: money(d.spent_usd), budget: money(d.budget_usd) }) : null;
      default: return null;
    }
  }
</script>

<BotFold title={t('bp.chron')} summary={tn('bp.chron.n', today)} bind:open blk="chronicle">
  {#if !events.length}<p class="none">{t('bp.chron.none')}</p>{/if}
  {#each days as d (d.key)}
    <section class="day" data-day={d.key} aria-label={d.head}>
      <h4 class="dh">{d.head}</h4>
      <ol class="evs">
        {#each d.list as e, i (e.ts + ':' + i)}
          {@const [ic, tone] = icon(e)}
          {@const wl = e.data.title ? workerLine(e) : null}
          {@const cl = convLine(e)}
          {@const ol = overLine(e)}
          {@const cw = copyWorkers(e)}
          <li class="ev" data-kind={e.kind} data-by={e.by} title={e.by === 'outside' ? t('bp.outsideHint') : undefined}>
            <span class="et num">{hm(e.ts)}</span>
            <span class="ei {tone}" aria-hidden="true"><Icon name={ic} size="s" /></span>
            <span class="ew">
              {#if wl}
                {wl[0]}{#if e.worker}<button type="button" class="w-link mono" title={t('bots.ev.open')} onclick={() => onworker(e.worker!)}>{oneLine(e.data.title, TITLE_MAX) || '—'}</button>{:else}<b class="mono">{oneLine(e.data.title, TITLE_MAX) || '—'}</b>{/if}{wl[1]}{#if (e.kind === 'worker_done' || e.kind === 'worker_failed' || e.kind === 'worker_limit') && e.data.cost_usd}<span class="cost num">{' · '}{money(e.data.cost_usd)}</span>{/if}
              {:else if cl}
                {@const title = String(e.data.title || (e.conv ?? '').slice(0, 8) || '—')}
                <!-- the quotes go with the title: a line does not break between them -->
                {cl[0]}{#if e.conv && onconv && hasConv(e.conv)}<button type="button" class="w-link conv" title={t('bp.ev.convOpen')} onclick={() => onconv(e.conv!)}>«{title}»</button>{:else}<b>«{title}»</b>{/if}{cl[1]}
              {:else if ol}
                <!-- (the title is the diary's — text within its bound; a worker's opens it, a conversation's is its name in quotes) -->
                {@const title = oneLine(e.data.title, TITLE_MAX) || oneLine(e.conv ? convTitle(e.conv) : '', TITLE_MAX) || '—'}
                {ol[0]}{#if e.conv && isWorker(e.conv)}<button type="button" class="w-link mono" title={t('bots.ev.open')} onclick={() => onworker(e.conv!)}>{title}</button>{:else}<b>{title}</b>{/if}{ol[1]}
              {:else if cw}
                {words(e)}<span class="cwk" data-copy-workers>{' · '}{cw.head}{' '}<button type="button" class="w-link mono" title={t('bots.ev.open')} onclick={() => onworker(cw.first.id)}>{cw.first.name}</button>{cw.rest}</span>
              {:else}{words(e)}{#if e.kind === 'sleep' && e.data.cost_usd}<span class="cost num">{' · '}{money(e.data.cost_usd)}</span>{/if}{/if}
            </span>
          </li>
        {/each}
      </ol>
    </section>
  {/each}
  {#if more}<button type="button" class="xs ghost more" disabled={loading} onclick={onmore}>{loading ? t('common.loading') : t('bp.chron.earlier')}</button>{/if}
</BotFold>

<style>
  .none { margin: 0; font-size: 12px; color: var(--fg-3); }
  .day { display: flex; flex-direction: column; gap: 4px; min-width: 0; }
  .dh { margin: 0; font-size: 11.5px; font-weight: 600; letter-spacing: .04em; color: var(--fg-3); padding-top: 2px; }
  .evs { list-style: none; margin: 0; padding: 0; display: flex; flex-direction: column; gap: 5px; min-width: 0; }
  .ev { display: flex; align-items: baseline; gap: 7px; min-width: 0; font-size: 12px; line-height: 1.45; color: var(--fg-2); }
  .ev[data-by="outside"] .ew { color: var(--warn); }
  .et { flex: none; width: 36px; color: var(--fg-3); font-size: 11.5px; }
  .ei { flex: none; width: 14px; display: inline-grid; place-items: center; color: var(--fg-3); align-self: center; }
  .ei.acc { color: var(--accent); } .ei.ok { color: var(--ok); } .ei.warn { color: var(--warn); } .ei.bad { color: var(--bad); }
  .ew { flex: 1 1 auto; min-width: 0; overflow-wrap: anywhere; }
  .ew b { font-weight: 500; color: var(--fg-1); }
  .w-link { display: inline; height: auto; min-height: 0; padding: 0 1px; border: 0; border-radius: 3px; background: transparent; color: var(--fg-1); font: inherit; font-family: var(--mono); font-size: .95em; font-weight: 500; text-align: left; white-space: normal; overflow-wrap: anywhere; text-decoration: underline dotted rgb(var(--accent-rgb) / .7); text-underline-offset: 3px; cursor: pointer; }
  .w-link:hover { color: var(--accent); }
  /* a conversation's title is the owner's words, not a worker's slug: the text's own font */
  .w-link.conv { font-family: inherit; font-size: inherit; }
  .cost { color: var(--fg-3); }
  .more { align-self: flex-start; color: var(--fg-3); }
  @media (pointer: coarse) { .more { min-height: 44px; } .ev { font-size: 13px; } }
</style>
