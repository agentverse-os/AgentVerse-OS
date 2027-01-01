<!-- An open room: the head, the feed, and under it who is at work, who answers, the field. "Members" stand beside the chat where the main area leaves it 520 px,
     else over it from the right; what a bot read and did lies over the room. It is one of two views of the part of the rooms (rooms/part.ts); the stage it stands in
     is the one of the section "Bots". -->
<script lang="ts">
  import { onMount, untrack } from 'svelte';
  import Icon from '../Icon.svelte';
  import RoomFaces from '../RoomFaces.svelte';
  import WakeSwitch from '../WakeSwitch.svelte';
  import { noPanesNow } from '../botViews';
  import { fold, foldTop } from '../fold.svelte';
  import { t, tn } from '../i18n';
  import { menu } from '../menu.svelte';
  import { actions, ui } from '../state.svelte';
  import { viewport } from '../viewport.svelte';
  import type { AnswerLine } from '../roomsLite';
  import RoomAll from './RoomAll.svelte';
  import RoomComposer from './RoomComposer.svelte';
  import RoomEmpty from './RoomEmpty.svelte';
  import RoomFeed from './RoomFeed.svelte';
  import RoomJobs from './RoomJobs.svelte';
  import RoomMembers from './RoomMembers.svelte';
  import RoomNowLines from './RoomNowLines.svelte';
  import RoomTrace from './RoomTrace.svelte';
  import { dropAsk } from './ask';
  import { editOf, edits, panelTitle } from './edit.svelte';
  import { leaveRoom, roomGone } from './host';
  import { isJobs } from './jobs.svelte';
  import { roomOf } from './open.svelte';
  import { askRemove, offScreen } from './leave';
  import { RoomPage } from './page.svelte';
  import { placeOf, wakes } from './say';
  import { namesAt } from './who';
  let { id, avail, onback }: { id: string; avail: number; onback?: () => void } = $props();
  // svelte-ignore state_referenced_locally (another room is another view: the section keys it by the id)
  const r = roomOf(id), room = $derived(r.shown), ws = $derived(room?.workspace ?? '');
  const named = $derived(namesAt(r.draft.text, r.bots)), problem = $derived(room?.problem ?? ''), place = $derived(problem ? '' : placeOf(ws));
  let field = $state<RoomComposer | null>(null), feed = $state<RoomFeed | null>(null), wide = $state(0);

  // ---------- what stands beside the room and over it
  const page = new RoomPage((at) => at === 'members' || at.startsWith('trace:') || isJobs(at));
  const SIDE = 'agents.room.side';
  let side = $state((() => { try { return localStorage.getItem(SIDE) !== 'off'; } catch { return true; } })());
  /** Beside the chat from 780 px of the main area: 260 for them, 520 for the chat. No panel stands in a window narrower than 900 px, nor where a fold divides the screen: the rule of a bot's own panels, botViews.ts
   *  (the window does not grow without the area) */
  const fits = $derived(avail >= 780 && !noPanesNow(fold.span)), beside = $derived(fits && side), over = $derived(page.at === 'members' && !beside);
  const trace = $derived.by(() => { const m = /^trace:([^:]+):(\d*)$/.exec(page.at); if (!m) return null; const l = m[2] ? r.lines.find((x) => x.n === Number(m[2])) : null; return { bot: m[1], line: l?.kind === 'answer' ? l : null }; });
  function keep(on: boolean) { side = on; try { if (on) localStorage.removeItem(SIDE); else localStorage.setItem(SIDE, 'off'); } catch { /* the device keeps nothing */ } }
  function members() { if (fits) keep(!side); else if (page.at === 'members') page.back(); else page.open('members'); }
  const ontrace = (bot: string, line: AnswerLine | null = null) => page.open(`trace:${bot}:${line?.n ?? ''}`);
  /** the schedule, one of its jobs: from the panel, from a line of the feed */
  const onjobs = () => { if (isJobs('jobs')) page.open('jobs'); }, onjob = (job: number) => { if (isJobs(`job:${job}`)) page.open(`job:${job}`); };
  // (the window grew and they stand beside the chat now: nothing lies over it any more)
  $effect(() => { if (beside && page.at === 'members') untrack(page.back); });
  /** Escape closes what lies over the room, wherever the focus is — unless a menu stands over that or a field in it has taken the key */
  function leave(e: KeyboardEvent) { if (e.key !== 'Escape' || e.defaultPrevented || menu.open || !page.at) return; e.preventDefault(); page.back(); }
  /** a face pressed, "Ask": what lies over the field goes first */
  function onface(bot: string) { if (page.at) page.back(); field?.ask(bot); }

  onMount(() => { const out = r.mount(), off = page.mount(); return () => { out(); off(); dropAsk(); offScreen(r); }; });
  // (where he was led — a line, the schedule, the panel —, taken once: when the room is there. Behind the line above: a page has its entry only once `page` is up)
  $effect(() => { const to = ui.roomTo; if (!to || to.id !== id || !r.room) return; untrack(() => { ui.roomTo = null; if (to.page === 'members') { if (!beside && page.at !== 'members') members(); } else if (to.page && isJobs(to.page)) page.open(to.page); else if (to.n) { if (page.at) page.open(''); void r.openAt(to.n); } }); });
  /** Somebody has written here. (What the owner has changed before that — a bot, the instructions — is a line too, and he sees it in the panel: how to begin stays on the screen) */
  const begun = $derived(r.older || r.unsent.length > 0 || r.lines.some((l) => l.kind !== 'note' || !['joined', 'out', 'about'].includes(l.code)));
  let empty = $state(false); $effect(() => { if (r.room && !r.lines.length) empty = true; });
  // (a room made a moment ago: the field takes the focus as soon as it is there)
  $effect(() => { if (field && r.fresh) { r.fresh = false; field.focus(); } });
  // The room is gone — deleted on another device, or never was: the list, and a word about it with what was not sent yet
  $effect(() => { if (r.gone && !r.removed) untrack(() => roomGone(id, r.forget())); });

  // ---------- a low screen: the feed beside the rest; a Fold half open: the feed above the fold, the rest under it
  const sideLower = $derived(viewport.side && wide >= 540 && fold.span !== 'tabletop'), lower = $derived(fold.span === 'tabletop');
  // (a room all bots of which were deleted keeps their faces: it can still be read)
  const faces = $derived((r.bots.length ? r.bots : r.members).map((b) => ({ avatar: b.avatar, name: b.name })));
  function onDrop(e: DragEvent) { e.preventDefault(); field?.drag(false); if (e.dataTransfer) field?.drop(e.dataTransfer); }
</script>

<svelte:window onkeydown={leave} />

<main class="main room-main" data-room={id}>
  <div class="top room-head">
    {#if ui.isPhone}<button class="icon ghost back" aria-label={t('bots.back')} title={t('bots.back')} onclick={() => page.out(() => (onback ? onback() : leaveRoom(id)))}><Icon name="chevronLeft" /></button>
    {:else}<button class="icon ghost burger" aria-label={t('bots.openList')} title={t('bots.openList')} aria-expanded={ui.popen} onclick={() => (ui.popen = !ui.popen)}><Icon name="menu" /></button>{/if}
    <RoomFaces bots={faces} />
    <button class="ghost rh" data-members aria-expanded={beside || over} title="{room?.name ?? ''} · {panelTitle()}" onclick={members}><b>{room?.name ?? ''}</b><span>{ws}{room ? ` · ${tn('rm.bots', room.bots.length)}` : ''}</span></button>
    <button class="icon sm ghost" aria-label={panelTitle()} title={panelTitle()} aria-expanded={beside || over} onclick={members}><Icon name="more" /></button>
  </div>
  <div class="content room-content">
    <div class="room" role="region" aria-label={room?.name} bind:clientWidth={wide} data-side-lower={sideLower ? '' : undefined} data-lower={lower ? '' : undefined} use:foldTop ondragover={(e) => { if (e.dataTransfer?.types.includes('Files')) { e.preventDefault(); field?.drag(true); } }} ondragleave={(e) => { if (!(e.currentTarget as HTMLElement).contains(e.relatedTarget as Node | null)) field?.drag(false); }} ondrop={onDrop}>
      {#if !r.room}
        <div class="room-wait">{#if r.error}<p role="alert">{t('rm.x.load', { why: r.error })}</p><button class="primary" onclick={() => void r.read()}>{t('rm.u.again')}</button>{:else}<p class="muted" role="status">{t('common.loading')}</p>{/if}</div>
      {:else}
        {#if begun}<RoomFeed bind:this={feed} {r} anew={empty} {onface} {ontrace} {onjob} onagain={(l) => { const said = r.unanswered(l); if (said !== null) field?.again(l.bot, said); }} />{:else if problem}<div class="room-feed"></div>{:else}<RoomEmpty {r} {onface} />{/if}
        <div class="room-low">
          {#if r.error}<div class="load-warning room-old" role="alert"><span>{t('rm.x.old', { why: r.error })}</span><button class="sm" onclick={() => void r.read()}>{t('rm.u.again')}</button></div>{/if}
          {#if problem}<div class="room-over-p" data-problem={problem}><p>{problem === 'workspace_gone' ? t('rm.x.wsGone', { workspace: ws }) : t(edits() ? 'rm.x.emptyAdd' : 'rm.x.empty')}</p>{#if problem === 'empty' && edits()}<button class="primary sm" data-add-first onclick={() => { editOf(r).adds = true; if (!beside) members(); }}><Icon name="plus" size="s" />{t('rm.m.add')}</button>{/if}<button class="danger sm" data-remove onclick={() => void askRemove(r)}><Icon name="trash" size="s" />{t('rm.m.delete')}</button></div>
          {:else}
            {#if place === 'starts'}<div class="room-down one" data-ws-starts={ws} role="status"><Icon name="play" size="s" /><p><b>{t('rm.x.starting')}</b></p></div>
            {:else if place}
              <div class="room-down" data-ws-down={ws}><Icon name="moon" size="s" /><p><b>{t('rm.x.stopped')}</b>{#if wakes(ws)}{' '}<span>{t('rm.x.wake')}</span>{/if}</p>
                <button class="sm" onclick={() => void actions.startWorkspace(ws)}><Icon name="play" size="s" />{t('panel.start')}</button><WakeSwitch {ws} compact /></div>
            {/if}
            <RoomNowLines {r} {ontrace} />
            <RoomAll {r} {named} onface={(b) => field?.toggle(b)} />
            <RoomComposer bind:this={field} {r} />
          {/if}
        </div>
      {/if}
    </div>
  </div>
</main>
{#if beside && r.room}<RoomMembers {r} over={false} onclose={() => keep(false)} {onface} {ontrace} {onjobs} />{/if}
{#if over && r.room}
  <div class="room-over" role="presentation" onclick={(e) => { if (e.target === e.currentTarget) page.back(); }}><RoomMembers {r} over onclose={page.back} {onface} {ontrace} {onjobs} /></div>
{/if}
{#if trace && r.room}{#key page.at}<RoomTrace {r} bot={trace.bot} line={trace.line} onclose={page.back} />{/key}{/if}
{#if isJobs(page.at) && r.room}<RoomJobs {r} at={page.at} go={(at) => page.open(at)} onclose={page.back} onfeed={page.feed} />{/if}
