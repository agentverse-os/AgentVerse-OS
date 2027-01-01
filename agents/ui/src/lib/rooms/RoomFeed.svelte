<!-- The feed of a room: the lines in their order, the money of a request under its last one, the card of a room that stands, the requests of the bots and of their
     workers for the owner's leave, and what he has written that is not there yet. An answer comes whole here, not line by line: following the end would push away
     the one he is reading. Left to itself the feed goes down only until the first line that has come stands at its top; what is below is counted, and a press leads
     to the first of it. Older lines come as he scrolls up, and the place stays. Led to an old line — a hit of the search — he has the page around it, and what is
     between it and the newest lines comes as he scrolls down (open.svelte.ts `openAt`): until then nothing of the end stands there, and the button leads to it. -->
<script lang="ts">
  import { onMount, tick, untrack } from 'svelte';
  import { t, tn } from '../i18n';
  import Icon from '../Icon.svelte';
  import { keepPlace } from '../fold.svelte';
  import { isQuestion, planOf } from '../pending';
  import { standSays } from '../rooms.svelte';
  import { data, ui } from '../state.svelte';
  import { bare, freshOf, looking, marks, PEEP, roomKey } from '../readMarks.svelte';
  import type { AnswerLine, NoteLine, RoomLine, RoomReq } from '../roomsLite';
  import RoomFeedLine from './RoomFeedLine.svelte';
  import RoomStand from './RoomStand.svelte';
  import RoomUnsent from './RoomUnsent.svelte';
  import { RequestCard } from './host';
  import { keep, keptOf } from './kept';
  import type { OpenRoom } from './open.svelte';
  import { dayOf, dayWords, sumWords } from './say';
  let { r, anew = false, onface, ontrace, onjob, onagain }: { r: OpenRoom; /** the room was empty when it was opened: all that is in it now has come since */ anew?: boolean; onface: (bot: string) => void; ontrace: (bot: string, line: AnswerLine | null) => void; /** a schedule of the room is opened */ onjob: (id: number) => void; onagain: (l: NoteLine) => void } = $props();
  let box = $state<HTMLElement | null>(null);

  const gone = $derived(!!r.shown?.problem), stands = $derived(!gone && !!r.live?.can.includes('continue'));
  const says = $derived(stands && r.live?.request ? standSays({ why: r.live.request.why, most: r.live.request.most, left: r.live.left, today: r.live.today }, (id) => r.bot(id).name) : null);
  /** a line, the day over it, the money under it */
  type Row = { l: RoomLine; day: string; sum: string; q: RoomReq | null };
  /** nobody had anything to say to this run: no money is said of it here, it is in its history; and what the owner has written with his own hand: a message the clock has sent is news to him */
  const quiet = (x: RoomLine) => (x.kind === 'owner' || x.kind === 'job') && !!x.quiet, his = (x: RoomLine) => x.kind === 'owner' && !x.job;
  /** (between the place he was led to and the newest lines something is missing: what is behind that is not shown yet) */
  const lines = $derived.by(() => { const g = r.gap; return g ? r.lines.filter((x) => x.n <= g.after) : r.lines; });
  const rows = $derived.by((): Row[] => {
    const l = lines, now = r.now, cut = r.gap ? l.at(-1)?.request : 0, last = new Map<number, number>(); for (const x of l) if (x.request) last.set(x.request, x.n);
    // (the card of a room that stands says itself that the workspace stopped: the note right over it is there again when the card goes)
    const shown = !r.gap && stands && r.live?.request?.why === 'workspace' && l.at(-1)?.kind === 'note' && (l.at(-1) as { code: string }).code === 'workspace' ? l.slice(0, -1) : l;
    return shown.map((x, i) => { const day = dayOf(x.at), q = x.request && last.get(x.request) === x.n ? r.requests[x.request] ?? null : null; return { l: x, day: day !== (i ? dayOf(l[i - 1].at) : dayOf(now)) ? dayWords(x.at, now) : '', sum: quiet(x) || (cut && x.request === cut) ? '' : sumWords(q), q }; });
  });
  /** (the money of a request that stands is said under its card) */
  const under = $derived(stands ? r.live?.request?.id ?? 0 : 0);
  /** the request whose sum was pressed: what it covers is said under it (a finger has no tooltip) */
  let told = $state(0);
  /** the requests of the hidden chats of this room, and of the workers started from them, as "Inbox" have them: the bot, what he or his worker asks */
  const asks = $derived.by(() => {
    if (gone) return []; const of = new Map(r.members.filter((m) => m.chat).map((m) => [m.chat, m.id])), ws = r.shown?.workspace;
    return (data.inbox?.waiting ?? []).flatMap((it) => {
      const s = it.session, own = (s as { room?: unknown }).room === r.id, by = !own && it.project === ws && s.bot?.kind === 'worker' ? of.get(s.bot.by ?? '') : undefined;
      // (one who is out of the room asks here for nothing: his chat is being stopped)
      if ((!own && !by) || !r.shown?.bots.includes(by ?? of.get(s.id) ?? s.bot?.id ?? '')) return [];
      return (it.pending ?? []).map((p) => ({ it, p, worker: !!by, bot: by ?? of.get(s.id) ?? s.bot?.id ?? '' }));
    });
  });
  const asked = (x: (typeof asks)[number]): string => t(isQuestion(x.p) ? (x.worker ? 'rm.wAsks' : 'rm.asks') : planOf(x.p) ? (x.worker ? 'rm.wPlan' : 'rm.plan') : x.worker ? 'rm.wLeave' : 'rm.leave', { bot: r.bot(x.bot).name });
  const unsent = $derived(r.unsent), ends = $derived(!r.gap);

  // ---------- the scroll. `auto` — it goes by itself: to the end, or no further than line `from`, the first one that has come since he was last at it with his hand, at the top of the feed. He takes it over by scrolling, and gives it back at the end
  let auto = $state(true), far = $state(false), fresh = $state(0), below = $state<'' | 'stand' | 'ask'>(''), from = 0, next = 0, size = '', stuck = false, was = 0;
  /** how far he has read the room, on whichever device: the last line seen to its end. `knows` — it is the service's word: with nothing `new0` all of it is read. With one of before, and before its first word, what this device keeps */
  // svelte-ignore state_referenced_locally (another room is another view; its word with the first lines is of the moment they are, that of the page may be older: open.svelte.ts `news`)
  const key = roomKey(r.id), first0 = r.news, knows = marks.on && (first0 !== undefined || marks.told > 0), new0 = !knows ? null : first0 !== undefined ? freshOf(first0) : marks.of(key), came = new0?.hand ?? 0;
  // svelte-ignore state_referenced_locally (as above)
  const before = !knows ? keptOf(r.id).seen : new0 ? new0.from : r.lines.at(-1)?.n ?? 0; let seen = before;
  /** 1 — he was led past lines he has not read: what is in sight there says nothing of those above, and nobody would tell him of them any more; 2 — he is on his way there. (A room this device has never read has none: all of it is old) */
  // svelte-ignore state_referenced_locally (how he came here)
  let led: 0 | 1 | 2 = (knows || before > 0) && ui.roomTo?.id === r.id && ui.roomTo.n ? 2 : 0;
  /** px: what stands over a line at the top; a last line cut by so little is read all the same; so near the end he is at it */
  const OVER = 4, CUT = 16, NEAR = 64, HEAD = 36;
  /** the card that waits for him while it stands below, by its first words: he is held at an answer he has not read — or among old lines —, and is to know that the room does not go on without him */
  const card = $derived(says && (r.gap || below === 'stand') ? says.title : asks.length && (r.gap || below === 'ask') ? asked(asks[0]) : '');
  const line = (n: number) => box?.querySelector<HTMLElement>(`[data-n="${n}"]`) ?? null;
  /** (read back: what the browser has made of it is no scroll of his) */
  function put(y: number) { if (box) { box.scrollTop = y; was = box.scrollTop; } }
  /** the next lines down did not come: the button in their place asks again */
  let short = $state(false);
  async function newer() { if (!r.gap || r.loadingNewer) return; short = false; short = !(await r.readNewer()); await tick(); settle(); }
  function settle() {
    if (!box) return;
    // (the line it stands at was folded away — a run nobody had anything to say to —: the next one that is there; of one he was led to this moment, on a page that was read before that, the grey line it went into)
    if (from && !line(from) && !r.lines.some((x) => x.n === from)) { if (sought) return lead(sought); from = r.lines.find((x) => x.n > from)?.n ?? 0; }
    if (auto) { const end = box.scrollHeight - box.clientHeight, e = from ? line(from) : null; put(e ? Math.min(end, e.getBoundingClientRect().top - box.getBoundingClientRect().top + box.scrollTop - OVER) : end); }
    look();
  }
  /** What is in sight: whether the end is, how many new answers wait below, which is the first of them; what was seen to its end is read */
  function look() {
    if (!box?.clientHeight) return; const v = box.getBoundingClientRect(), all = box.querySelectorAll<HTMLElement>('[data-n]'); far = box.scrollHeight - box.scrollTop - box.clientHeight >= NEAR; let k = all.length - 1, wait = 0, first = 0;
    for (; k >= 0; k--) { const e = all[k], b = e.getBoundingClientRect(), n = Number(e.dataset.n); if (b.bottom <= v.bottom + CUT) break; if (n > seen && e.matches('.rl') && b.top > v.top + 2 * OVER) { wait++; first = n; } }
    const n = k < 0 ? 0 : Number(all[k].dataset.n), c = box.querySelector<HTMLElement>('.room-card, .inbox .item'); fresh = wait; next = first; if (r.gap) { far = true; if (!short && box.scrollHeight - box.scrollTop - box.clientHeight < 240) void newer(); } below = !c || c.getBoundingClientRect().top + HEAD <= v.bottom ? '' : c.matches('.room-card') ? 'stand' : 'ask';
    // (he has come up to the first of them)
    if (led === 1 && Number(all[0]?.dataset.n) <= seen + 1 && ![...all].some((e) => Number(e.dataset.n) > seen && e.getBoundingClientRect().bottom <= v.top)) led = 0;
    if (n > seen && !led && (knows ? looking.on : document.visibilityState === 'visible')) { seen = n; keep(r.id, { seen }); } saw();
  }
  /** What has been in sight for a second while he looks is told to the service, if there is something new there. (A room he has put aside while it is open is read when he comes to it again) */
  let dwell: ReturnType<typeof setTimeout> | undefined, covered = false;
  function saw() {
    // (something lies over it: `covered`, until it is gone)
    if (covered) covered = !clear(); const f = marks.of(key), on = looking.on && !led && !covered && !(f?.hand && f.hand !== came); marks.watch(key, on && !far ? came : null);
    clearTimeout(dwell); if (covered && looking.on) dwell = setTimeout(saw, PEEP); else if (f && on) dwell = setTimeout(() => { const f = marks.of(key); if (!f || !looking.on || led || (f.hand && f.hand !== came)) return; if (clear()) marks.read(key, { n: seen, hand: f.hand }); else { covered = true; saw(); } }, 1000);
  }
  /** the last line he has seen lies under nothing */
  const clear = () => bare(box ?? null, line(seen)?.getBoundingClientRect().bottom ?? box?.getBoundingClientRect().bottom ?? 0);
  $effect(() => { void [marks.of(key)?.of, marks.of(key)?.hand, looking.on]; untrack(look); });
  onMount(() => { r.news = undefined; return () => { clearTimeout(dwell); marks.watch(key, null); }; });
  function toEnd() { led = 0; if (r.gap) { r.latest(); void tick().then(toEnd); return; } auto = true; from = 0; settle(); }
  /** the first answer below that he has not read, its name at the top; with none, the end. (From an old place he is led as into a room that is opened: to the first line this device has not seen) */
  function jump() { if (!next && r.gap) { led = 0; r.latest(); void tick().then(() => { from = seen || knows ? r.lines.find((x) => x.n > seen)?.n ?? 0 : 0; auto = true; settle(); }); return; } if (!next) return toEnd(); auto = true; from = next; settle(); }
  /** Line `n`, or the next one that is there — of a run that was folded away the grey line right before it, where it went —: at the top of the feed, and marked for a moment, as a chat does it (Chat.svelte `focusSeq`). One that has not come: the end */
  let sought = 0;
  function lead(n: number) {
    const all = [...(box?.querySelectorAll<HTMLElement>('[data-n]') ?? [])], k = all.findIndex((x) => Number(x.dataset.n) >= n), before = k < 0 ? all.at(-1) : all[k - 1], e = Number(all[k]?.dataset.n) !== n && before?.dataset.runLine === 'quiet' ? before : all[k]; if (!e) return toEnd();
    auto = true; from = Number(e.dataset.n); led = (knows || seen > 0) && from > seen + 1 ? 1 : 0; short = false; sought = 0; settle(); sought = n; e.classList.add('hit'); setTimeout(() => { e.classList.remove('hit'); if (sought === n) sought = 0; }, 3000);
  }
  // (the room says where: a line he was led to; 0 — the end, for what he has done himself stands there)
  $effect(() => { const to = r.goal; if (!to || !box) return; untrack(() => { r.goal = null; void tick().then(() => (to.n ? lead(to.n) : toEnd())); }); });
  /** a feed that goes by itself stays where it is to be when its box changes: that scroll is not his */
  function boxed(): boolean { if (!box) return false; const s = `${box.clientWidth}x${box.clientHeight}`; if (s === size) return false; size = s; if (auto) settle(); else { was = box.scrollTop; look(); } return true; }
  function onScroll() {
    if (!box || boxed()) return; const top = box.scrollTop, his = Math.abs(top - was) > 1; was = top;
    // (a line that came between the feed's own scroll and this word of it has moved the end, not him)
    if (his) { if (led === 2) led = 0; auto = !r.gap && box.scrollHeight - top - box.clientHeight < NEAR; from = 0; look(); } else settle();
    if (top >= 240) stuck = false; else if (r.older && !r.loadingOlder && !stuck) void older(true);
  }
  /** (older lines that did not come by the scroll are not asked for at its every step: the button says so and asks, or the next time he comes up here) */
  async function older(quiet = false) { if (!box) return; const high = box.scrollHeight, top = box.scrollTop; if (!(await r.readOlder(quiet))) { stuck = true; return; } stuck = false; await tick(); if (box) { put(top + box.scrollHeight - high); look(); } }
  onMount(() => {
    const ro = new ResizeObserver(() => { boxed(); }), back = () => look(); if (box) { ro.observe(box); if (box.firstElementChild) grown.observe(box.firstElementChild, { box: 'border-box' }); }
    document.addEventListener('visibilitychange', back); const free = keepPlace(() => box, 'data-n', () => auto); return () => { ro.disconnect(); grown.disconnect(); document.removeEventListener('visibilitychange', back); free(); };
  });
  // (what stands in the feed grows after it was drawn — a picture, a formula, a table, a card at its end)
  const grown = new ResizeObserver(() => settle());
  // svelte-ignore state_referenced_locally (how it was when the feed appeared)
  let opens = !anew, had = 0, mine = 0, live = $state('');
  $effect(() => {
    const l = r.lines, last = l.at(-1)?.n ?? 0, n = unsent.length;
    // (his own message brings him down)
    if (n > mine) void tick().then(toEnd); mine = n;
    if (last <= had) { opens = false; return; } const first = opens, news = l.filter((x) => x.n > (first ? (knows ? before : before || last) : had)); had = last; opens = false;
    // …and one from another device too, where the feed goes by itself: what comes behind it is the news. A room that is opened stands at the first line this device has not seen
    if (first) from = news[0]?.n ?? 0; else if (auto && !r.gap) { const own = news.findLastIndex(his); if (own >= 0) from = 0; from ||= news.slice(own + 1).find((x) => !his(x))?.n ?? 0; }
    void tick().then(settle); if (first) return;
    // (a reader hears the name and the first line, not the whole of it)
    const a = news.findLast((x) => x.kind === 'answer'); if (a) live = `${r.bot(a.bot).name}: ${a.text.split('\n').find((x) => x.trim())?.slice(0, 200) ?? ''}`;
  });
  // A run that ended quietly takes its line out of the feed, or makes a low grey one of it, over what he reads: the first line in sight that stays as it was keeps
  // its place. A feed that goes by itself knows its own svelte-ignore state_referenced_locally (as above)
  let held = r.lines;
  $effect.pre(() => {
    const now = r.lines; untrack(() => {
      const was = held; held = now; if (!box || auto || was === now) return; const old = new Map(was.map((x) => [x.n, quiet(x)])), stays = new Set(now.filter((x) => old.get(x.n) === quiet(x)).map((x) => x.n)), top = box.getBoundingClientRect().top;
      const e = [...box.querySelectorAll<HTMLElement>('[data-n]')].find((x) => stays.has(Number(x.dataset.n)) && x.getBoundingClientRect().bottom > top); if (!e) return; const n = Number(e.dataset.n), y = e.getBoundingClientRect().top;
      void tick().then(() => { const d = (line(n)?.getBoundingClientRect().top ?? y) - y; if (box && Math.abs(d) > .5) { put(box.scrollTop + d); look(); } });
    });
  });
  export function end() { toEnd(); }
</script>

{#snippet money(q: number, words: string)}<button class="ghost rl-sum" title={t('rm.sumTip')} data-sum={q} aria-expanded={told === q} onclick={() => { told = told === q ? 0 : q; }}>{words}</button>{#if told === q}<p class="rl-tip">{t('rm.sumTip')}</p>{/if}{/snippet}

<div class="room-feed" bind:this={box} role="log" aria-live="off" aria-label={r.shown?.name} data-auto={auto} onscroll={onScroll}>
  <div class="room-in">
    {#if r.older}<button class="room-older" disabled={r.loadingOlder} onclick={() => void older()}>{r.loadingOlder ? t('common.loading') : t('chat.earlier', { n: Math.min(50, r.lines[0].n - 1) })}</button>{/if}
    {#each rows as x (x.l.n)}
      {#if x.day}<div class="room-day" role="separator"><span>{x.day}</span></div>{/if}
      <RoomFeedLine l={x.l} {r} {onface} {ontrace} {onjob} {onagain} />
      {#if x.sum && x.q && x.q.id !== under}{@render money(x.q.id, x.sum)}{/if}
    {/each}
    {#if r.gap}<button class="room-older" data-newer disabled={!short} onclick={() => void newer()}>{t(short ? 'rm.u.again' : 'common.loading')}</button>{/if}
    {#if ends && says}<RoomStand {r} {says} />{#if sumWords(r.live?.request)}{@render money(under, sumWords(r.live?.request))}{/if}{/if}
    {#if ends && asks.length}<div class="inbox">{#each asks as x (`${x.it.session.id}:${x.p.request_id}`)}<RequestCard it={x.it} p={x.p} told>{#snippet head()}<div class="who"><b>{asked(x)}</b></div>{/snippet}</RequestCard>{/each}</div>{/if}
    {#if ends}{#each unsent as u (u.rid)}<RoomUnsent {r} {u} />{/each}{/if}
  </div>
</div>
<div class="room-live" aria-live="polite">{live}</div>
{#if (fresh || far || card) && r.lines.length}<button class="room-jump" class:fresh={fresh > 0} class:waits={!fresh && !!card} onclick={jump}><Icon name="chevD" size="s" /><span>{fresh ? tn('chat.unread', fresh) : card || t('chat.latest')}</span></button>{/if}
