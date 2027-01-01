<script module lang="ts">
  import { roomApi, roomRefusal, type NewRoom } from '../roomsLite';
  import { OfflineError } from '../api';
  import { randomKey, unheard } from '../flowsLite';
  import { rooms } from '../rooms.svelte';

  /** What was typed stays when the form is left for another part of the app; "Cancel" forgets it. `lead` '' — the first one checked */
  class Draft {
    ws = $state(''); name = $state(''); bots = $state.raw<string[]>([]); lead = $state('');
    /** the press that is on its way: what it makes is what was pressed, whatever happens to the answer */
    making = $state.raw<NewRoom | null>(null); no = $state('');
    /** made while another part of the app was on the screen; `left` — the form itself was left: what comes then only stands in the list */
    made = ''; left = false;
    get leads(): string { return this.bots.includes(this.lead) ? this.lead : this.bots[0] ?? ''; }
    clear() { this.ws = this.name = this.lead = this.no = ''; this.bots = []; }
  }
  const draft = new Draft();
  let shown: ((id: string) => void) | null = null;
  /** Asked again until the room comes or a refusal does, under the same `rid`: two presses, two answers lost on the way are one room */
  async function make(b: NewRoom) {
    draft.making = b; draft.no = '';
    for (let i = 0; ; i++) {
      try { const a = await roomApi.create(b); if (draft.making !== b) { void rooms.read(); return; } draft.making = null; draft.clear(); rooms.take(a.room); void rooms.read(); if (shown) shown(a.room.id); else if (!draft.left) draft.made = a.room.id; return; }
      catch (e) {
        if (draft.making !== b) return; if (!unheard(e) && !(e instanceof OfflineError)) { draft.making = null; draft.no = roomRefusal(e); return; }
        await new Promise<void>((ok) => { const go = () => { clearTimeout(c); window.removeEventListener('online', go); ok(); }, c = setTimeout(go, [1000, 3000][i] ?? 5000); window.addEventListener('online', go); }); if (draft.making !== b) return;
      }
    }
  }
</script>

<!-- A new room (picture 3 of the design): the workspace, the name, two to six of its bots; the first one checked leads until another is chosen. "Create" says under
     it what is missing. From the press to its answer the form is locked, and what was pressed is what is made. -->
<script lang="ts">
  import { onMount, untrack } from 'svelte';
  import BotAvatar from '../BotAvatar.svelte';
  import Icon from '../Icon.svelte';
  import { roleLabel } from '../bots';
  import { t } from '../i18n';
  import { data, ui } from '../state.svelte';
  import { oneLine } from '../flowsLite';
  import { ROOM_SIZE } from '../roomsLite';
  import { roomOf } from './open.svelte';
  import { RoomPage } from './page.svelte';
  let { workspace, oncancel, ondone }: { workspace: string | null; oncancel: () => void; ondone: (id: string) => void } = $props();
  const uid = $props.id();
  const page = new RoomPage((at) => at === 'form');
  let root = $state<HTMLElement | null>(null), done = '';

  const botsOf = (ws: string) => data.bots.filter((b) => b.workspace === ws).sort((x, y) => x.created_at - y.created_at || x.name.localeCompare(y.name));
  /** why no room can be made in a workspace; '' — it can */
  function not(ws: string): string {
    if (botsOf(ws).length < ROOM_SIZE.bots_min) return t('rm.f.few'); if (rooms.of(ws).length >= rooms.max) return t('rm.f.full', { max: rooms.max });
    // (the workspace's agent was seen, and knows no rooms. One that stands comes up with the present agent)
    const p = data.project(ws); return p?.status === 'running' && (p.adapter as { bot_rooms?: unknown } | null | undefined)?.bot_rooms === 0 ? t('rm.f.old') : '';
  }
  // (the ones that run first; the one the form was opened from is chosen, else the first that can have a room)
  const places = $derived([...data.projects].sort((a, b) => Number(b.status === 'running') - Number(a.status === 'running')).map((p) => ({ name: p.name, up: p.status === 'running', no: not(p.name) })));
  const ws = $derived(places.some((p) => p.name === draft.ws && !p.no) ? draft.ws : (places.find((p) => p.name === workspace && !p.no) ?? places.find((p) => !p.no))?.name ?? '');
  const bots = $derived(ws ? botsOf(ws) : []), picked = $derived(draft.bots.filter((id) => bots.some((b) => b.id === id))), leads = $derived(picked.includes(draft.lead) ? draft.lead : picked[0] ?? '');
  const name = $derived(oneLine(draft.name, ROOM_SIZE.name)), locked = $derived(!!draft.making), most = $derived(picked.length >= ROOM_SIZE.bots_max);
  const missing = $derived(!ws ? t('rm.f.needWs') : !name ? t('rm.f.needName') : picked.length < ROOM_SIZE.bots_min ? t('rm.f.needBots') : '');

  function check(id: string) { draft.no = ''; draft.bots = picked.includes(id) ? picked.filter((x) => x !== id) : most ? picked : [...picked, id]; }
  function go() { if (locked || missing) return; void make({ rid: randomKey(), workspace: ws, name, bots: [...picked], lead: leads }); }
  /** (left while the room is being made: it stands in the list when it comes) */
  function cancel() { draft.making = null; draft.clear(); page.back(); }
  onMount(() => {
    draft.left = false; if (!rooms.list) void rooms.read(); const off = page.mount(); page.open('form'); shown = (id) => { done = id; roomOf(id).fresh = true; page.back(); };
    if (draft.made) { const id = draft.made; draft.made = ''; shown(id); } else if (!ui.coarse) root?.querySelector<HTMLElement>('[data-name]')?.focus({ preventScroll: true });
    return () => { off(); shown = null; };
  });
  // Every way out goes through the browser's history, so none leaves an entry behind: Back of the phone, "‹" and Escape keep what was typed, "Cancel" has forgotten it, a room that was made opens
  let was = ''; $effect(() => { const at = page.at; untrack(() => { if (was && !at) { if (done) ondone(done); else { draft.left = true; oncancel(); } } was = at; }); });
</script>

<svelte:window onkeydown={(e) => { if (e.key === 'Escape' && !e.defaultPrevented && (e.target === document.body || root?.contains(e.target as Node))) page.back(); }} />

<main class="main room-main" data-room-new bind:this={root}>
  <div class="top room-head"><button class="icon ghost back" aria-label={t('bots.back')} title={t('bots.back')} data-back onclick={page.back}><Icon name="chevronLeft" /></button><h1 id="{uid}-h">{t('rm.f.title')}</h1></div>
  <form class="content room-form" aria-labelledby="{uid}-h" aria-busy={locked} onsubmit={(e) => { e.preventDefault(); go(); }}>
    <div class="rf-in">
      <div class="rf-f"><label for="{uid}-ws">{t('rm.f.ws')}</label>
        <select id="{uid}-ws" data-ws value={ws} disabled={locked} onchange={(e) => { draft.ws = e.currentTarget.value; draft.bots = []; draft.lead = ''; draft.no = ''; }}>
          {#if !ws}<option value="">—</option>{/if}{#each places as p (p.name)}<option value={p.name} disabled={!!p.no}>{p.name}{p.no ? ` · ${p.no}` : p.up ? '' : ` · ${t('bots.ws.stopped')}`}</option>{/each}
        </select></div>
      <div class="rf-f"><label for="{uid}-n">{t('rm.f.name')}</label><input id="{uid}-n" data-name type="text" maxlength={ROOM_SIZE.name} autocomplete="off" disabled={locked} bind:value={draft.name} oninput={() => (draft.no = '')} /></div>
      {#if bots.length}
        <fieldset class="rf-f" disabled={locked}><legend>{t('rm.f.who')}</legend>
          <div class="rf-bots">
            {#each bots as b (b.id)}
              {@const on = picked.includes(b.id)}
              <div class="rf-bot" class:on>
                <label><input type="checkbox" checked={on} disabled={!on && most} data-pick={b.id} onchange={() => check(b.id)} /><BotAvatar avatar={b.avatar} size={28} compact /><span class="rf-n"><b>{b.name}</b>{#if b.role && b.role !== 'custom' && b.role !== b.name}<small>{roleLabel(b.role)}</small>{/if}</span></label>
                {#if on}<label class="rf-lead"><input type="radio" name="{uid}-lead" checked={leads === b.id} aria-label={t('rm.f.leads', { bot: b.name })} data-lead={b.id} onchange={() => { draft.lead = b.id; }} /><span>{t('rm.lead')}</span></label>{/if}
              </div>
            {/each}
          </div>
          {#if picked.length >= ROOM_SIZE.bots_min}<p class="hint" data-lead-hint>{t('rm.f.lead')}</p>{/if}
          {#if most && bots.length > ROOM_SIZE.bots_max}<p class="hint" data-six>{t('rm.f.six')}</p>{/if}
        </fieldset>
      {/if}
    </div>
    <div class="rf-foot"><div class="rf-in">
      {#if draft.no}<p class="rf-no" role="alert">{draft.no}</p>{/if}
      <div class="rf-acts"><button type="button" data-cancel onclick={cancel}>{t('rt.cancel')}</button><span class="rf-why" role="status">{locked ? '' : missing}</span><button class="primary" data-create disabled={locked || !!missing}>{locked ? t('rm.f.making') : t('rm.f.create')}</button></div>
    </div></div>
  </form>
</main>
