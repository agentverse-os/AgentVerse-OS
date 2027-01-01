<!-- "Members": who is in the room and what he does now, today's money, the day limit, "Delete the room". Beside the chat, or over it from the right. A press on a
     bot opens what can be done with him. Once its part is there the panel is "Room": the name stands over the bots, the list to add one from under them — it opens
     in its place, one press adds —, then the instructions for all and the schedule, "Start over" at the end; a bot can be taken out by his menu, and the panel
     stays open. -->
<script lang="ts">
  import { onMount, tick, untrack } from 'svelte';
  import BotAvatar from '../BotAvatar.svelte';
  import Icon from '../Icon.svelte';
  import { roleLabel } from '../bots';
  import { locale, t } from '../i18n';
  import { menu, type MenuItem } from '../menu.svelte';
  import { data, money, ui } from '../state.svelte';
  import { toast } from '../toast.svelte';
  import { usd } from '../flowsLite';
  import { ROOM_SIZE, type RoomBot } from '../roomsLite';
  import { marks, roomKey } from '../readMarks.svelte';
  import RoomAbout from './RoomAbout.svelte';
  import RoomJobsRow from './RoomJobsRow.svelte';
  import RoomName from './RoomName.svelte';
  import { editOf, edits, panelTitle } from './edit.svelte';
  import { askAnew, askRemove, bringIn, takeOut } from './leave';
  import type { OpenRoom } from './open.svelte';
  import { backToRoom } from './page.svelte';
  import { memberDoes } from './say';
  let { r, over, onclose, onface, ontrace, onjobs }: { r: OpenRoom; over: boolean; onclose: () => void; onface: (bot: string) => void; ontrace: (bot: string) => void; /** the schedule of the room is opened */ onjobs: () => void } = $props();
  const uid = $props.id(), MOST = 100_000;
  const room = $derived(r.shown), today = $derived(r.live?.today ?? null), alive = $derived(!!room && !room.problem);
  let side = $state<HTMLElement | null>(null);
  onMount(() => { if (over) side?.querySelector<HTMLElement>('[data-close]')?.focus({ preventScroll: true }); const out = editOf(r).mount(); return () => { if (menu.open && shown) menu.close(); out(); }; });

  function bot(el: HTMLElement, b: RoomBot) {
    const items: MenuItem[] = [
      ...(alive ? [{ icon: 'chat', label: t('rm.m.ask'), on: () => onface(b.id) }] : []), ...(alive && room?.lead !== b.id ? [{ icon: 'check', label: t('rm.m.lead'), on: () => void r.save({ lead: b.id }).then((no) => { if (no) toast(no, 'bad'); }) }] : []),
      { icon: 'bot', label: t('rm.m.open'), on: () => { if (over) backToRoom(r.id, b.id); ui.openBot(b.id); } }, ...(b.chat ? [{ icon: 'eye', label: t('rm.trace'), on: () => ontrace(b.id) }] : []),
      ...(mine && can ? [{ sep: true }, only ? { icon: 'x', label: t('rm.m.out'), hint: t('rm.m.outLast'), disabled: true } : { icon: 'x', label: t('rm.m.out'), danger: true, on: () => void takeOut(r, b.id).then(home) }] : []),
    ];
    menu.show(el, items); shown = b.id;
  }

  // ---------- who can be added, a new beginning
  const mine = $derived(edits()), /** its workspace is there: something can be changed */ can = $derived(!!room && room.problem !== 'workspace_gone'), only = $derived(r.bots.length === 1);
  let picking = $state(false), /** whose menu is open */ shown = $state(''), add = $state<HTMLButtonElement | null>(null);
  const others = $derived(data.bots.filter((b) => b.workspace === room?.workspace && !room.bots.includes(b.id)).sort((x, y) => x.created_at - y.created_at || x.name.localeCompare(y.name)));
  /** he was here and has his chat still */
  const knows = (id: string) => r.members.some((m) => m.id === id && !!m.chat);
  /** whoever works by the keys and has lost his place with the row that went */
  const home = () => { if (!ui.coarse) void tick().then(() => { if (!document.activeElement || document.activeElement === document.body) add?.focus({ preventScroll: true }); }); };
  function join(id: string) { picking = false; home(); void bringIn(r, id); }
  /** What is pressed puts other rows under the finger — a field goes, a bot comes or goes, the list is shut —: a second tap in a hurry is not meant for them */
  let still = $state(false), first = true; $effect(() => { void [mine && editOf(r).naming, mine && editOf(r).open, picking, r.bots.length]; if (first) { first = false; return; } still = true; const c = setTimeout(() => { still = false; }, 350); return () => clearTimeout(c); });
  $effect(() => { const e = editOf(r); if (mine && e.adds) untrack(() => { e.adds = false; picking = true; }); });
  /** (nothing was said since it began anew: there is nothing to forget) */
  const fresh = $derived((r.lines.at(-1)?.n ?? 0) <= r.anew);
  /** the divider stands at the end of the feed: what lies over it goes */
  async function anew() { if ((await askAnew(r)) && over) onclose(); }

  /** Escape shuts the list alone */
  function shut(e: KeyboardEvent) { if (e.key !== 'Escape' || !picking) return; e.preventDefault(); e.stopPropagation(); picking = false; add?.focus({ preventScroll: true }); }

  // ---------- the day limit
  let editing = $state(false), typed = $state(''), no = $state(''), busy = $state(false), field = $state<HTMLInputElement | null>(null);
  /** what is typed as dollars: a comma is a point, two places at most; null — it is no sum the service takes */
  const sum = $derived.by((): number | null => { const s = String(typed).trim().replace(',', '.'); return /^\d{1,6}(\.\d{0,2})?$/.test(s) && Number(s) <= MOST ? Number(s) : null; });
  function edit() { typed = today?.limit_usd ? String(today.limit_usd).replace('.', locale().startsWith('en') ? '.' : ',') : ''; no = ''; editing = true; void tick().then(() => { field?.focus(); field?.select(); }); }
  async function limit(v: number | null) {
    if (busy) return; if (v === null) { no = t('rm.m.range', { max: MOST.toLocaleString(locale()) }); field?.focus(); return; } busy = true; no = ''; const said = await r.save({ day_usd: v }); busy = false; if (said) no = said; else { editing = false; void tick().then(() => side?.querySelector<HTMLElement>('[data-limit]')?.focus({ preventScroll: true })); }
  }
  const limitSays = $derived(!today?.limit_usd ? t('rm.m.none') : today.added_usd ? t('rm.m.added', { limit: usd(today.limit_usd), added: usd(today.added_usd) }) : usd(today.limit_usd));

  /** "Mark as read" or "Mark as unread": one line of what a menu of a chat has */
  const mark = $derived(room ? marks.menu(roomKey(r.id), r.lines.some((l) => l.kind === 'answer'))[0] ?? null : null);
  let removing = $state(false);
  async function remove() { removing = true; await askRemove(r); removing = false; }
</script>

{#snippet bots()}
  {#each r.bots as b (b.id)}
    {@const does = memberDoes(alive ? r.turns.find((x) => x.bot === b.id) : undefined, room?.workspace ?? '')}
    <button class="ghost rs-bot" data-member={b.id} aria-haspopup="menu" aria-expanded={mine ? menu.open && shown === b.id : undefined} onclick={(e) => { e.stopPropagation(); bot(e.currentTarget as HTMLElement, b); }}><BotAvatar avatar={b.avatar} size={28} compact /><span><b>{b.name}</b><small class:warn={does.dot === 'waiting'}>{room?.lead === b.id ? `${t('rm.lead')} · ` : ''}{does.words}</small></span>{#if mine}<Icon name="more" size="s" />{/if}</button>
  {/each}
{/snippet}

<aside class="room-side" class:edit={edits()} bind:this={side} aria-labelledby="{uid}-h" data-room-side={over ? 'over' : 'beside'}>
  <div class="dock-head"><h2 id="{uid}-h">{panelTitle()}</h2><button class="icon sm ghost" data-close aria-label={t('common.close')} title={t('common.close')} onclick={onclose}><Icon name="x" /></button></div>
  <div class="rs-body" class:still={mine && still}>
    {#if mine}
      <RoomName {r} />
      <div class="rs-sec">
        {@render bots()}
        <div class:rs-pick={picking}>
          <button class="ghost rs-add" data-add bind:this={add} aria-expanded={picking} disabled={!can} onkeydown={shut} onclick={() => { picking = !picking; }}><i><Icon name={picking ? 'chevU' : 'plus'} size="s" /></i><span>{t('rm.m.add')}</span></button>
          {#if picking}
            {#if r.bots.length >= ROOM_SIZE.bots_max}<p class="rs-hint" data-add-no="full">{t('rm.r.full')}</p>
            {:else if !others.length}<p class="rs-hint" data-add-no="none">{t('rm.m.noOthers', { workspace: room?.workspace ?? '' })}</p>
            {:else}
              {#each others as b (b.id)}
                {@const small = knows(b.id) ? t('rm.m.remembers') : b.role && b.role !== 'custom' && b.role !== b.name ? roleLabel(b.role) : ''}
                <button class="ghost rs-new" data-new={b.id} onkeydown={shut} onclick={() => void join(b.id)}><BotAvatar avatar={b.avatar} size={28} compact /><span><b>{b.name}</b>{#if small}<small>{small}</small>{/if}</span><Icon name="plus" size="s" /></button>
              {/each}
              {#if others.some((b) => !knows(b.id))}<p class="rs-hint">{t('rm.m.addHint')}</p>{/if}
            {/if}
          {/if}
        </div>
      </div>
      <div class="rs-sec"><RoomAbout {r} /><RoomJobsRow {r} onopen={onjobs} /></div>
    {:else}{@render bots()}<RoomJobsRow {r} onopen={onjobs} />{/if}
    {#if today}
      <div class="rs-money">
        <div class="rs-row" data-today><span>{t('rm.m.today')}</span><b>{money(today.usd)}</b>{#if today.unpriced}<small>{t('rm.m.unpriced')}</small>{/if}</div>
        {#if editing}
          <form class="rs-limit" onsubmit={(e) => { e.preventDefault(); void limit(sum); }}>
            <label for="{uid}-l">{t('rm.m.limit')}</label>
            <span class="money"><i>$</i><input bind:this={field} bind:value={typed} id="{uid}-l" inputmode="decimal" autocomplete="off" aria-invalid={no ? 'true' : undefined} onkeydown={(e) => { if (e.key === 'Escape') { e.preventDefault(); e.stopPropagation(); editing = false; } }} /></span>
            <span class="rs-acts"><button class="sm primary" disabled={busy || !String(typed).trim()}>{t('common.save')}</button><button class="sm" type="button" disabled={busy} onclick={() => void limit(0)}>{t('rm.m.noLimit')}</button></span>
            {#if no}<p class="rs-no" role="alert">{no}</p>{/if}
          </form>
        {:else}<button class="ghost rs-row" data-limit disabled={!alive} onclick={edit}><span>{t('rm.m.limit')}</span><b>{limitSays}</b></button>{/if}
      </div>
    {/if}
    <span class="rs-gap"></span>
    {#if mark}<button class="rs-del" data-mark={mark.icon} onclick={() => { mark.on?.(); if (over) onclose(); }}><Icon name={mark.icon!} size="s" />{mark.label}</button>{/if}
    {#if mine}<button class="rs-del" data-anew-ask disabled={!alive || fresh} onclick={() => void anew()}><Icon name="refresh" size="s" />{t('rm.m.anew')}</button>{/if}
    <button class="danger rs-del" data-delete disabled={removing} onclick={() => void remove()}><Icon name="trash" size="s" />{t('rm.m.delete')}</button>
  </div>
</aside>
